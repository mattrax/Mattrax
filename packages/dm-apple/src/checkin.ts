import { Context, Effect, Layer, Predicate, Schema } from "effect";
import type { HttpClient } from "effect/http";
import { Crypto } from "@mattrax/crypto";
import {
  AppleDeviceEvent,
  CheckinScope,
  ManagementBackend,
} from "@mattrax/management-backend";
import type {
  AppleDeviceEventResult,
  AppleReturnToServiceConfiguration,
} from "@mattrax/management-backend";
import {
  DeviceUnenrolled,
  MdmError,
  resolveCheckinChannel,
} from "./schema.js";
import { toMdmError } from "./errors.js";
import type {
  AuthenticatePlist,
  CheckOutPlist,
  CommandResultPlist,
  DDMStatusReport,
  GetTokenPlist,
  TokenUpdatePlist,
  UserAuthenticatePlist,
} from "./schema.js";
import { PlistValue } from "@mattrax/plist";
import { AppleMdmOrigin, AppleRequestIdentity, appleCheckinScope } from "./request.js";

function base64ToHex(base64: string): string {
  const cleaned = base64.replaceAll(/\s/g, "");
  const padded = cleaned.padEnd(cleaned.length + ((4 - (cleaned.length % 4)) % 4), "=");
  const binary = atob(padded);

  return Array.from(binary)
    .map((c) => c.charCodeAt(0).toString(16).padStart(2, "0"))
    .join("");
}

function deterministicUuid(input: string): Effect.Effect<string, MdmError> {
  return Crypto.sha256(new TextEncoder().encode(input).buffer).pipe(
    Effect.map((hash) => {
      const bytes = new Uint8Array(hash).slice(0, 16);
      bytes[6] = (bytes[6] & 0x0f) | 0x50;
      bytes[8] = (bytes[8] & 0x3f) | 0x80;

      const hex = Array.from(bytes)
        .map((b) => b.toString(16).padStart(2, "0"))
        .join("");

      return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
    }),
    Effect.mapError(
      (cause) => new MdmError({ message: "Failed to create deterministic UUID", cause }),
    ),
  );
}

const PlistDictionary = Schema.Record(Schema.String, PlistValue);

const [
  AuthenticateEvent,
  UserAuthenticateEvent,
  TokenUpdateEvent,
  CheckOutEvent,
  BootstrapTokenEvent,
  CommandResultEvent,
  DeclarationStatusEvent,
  WatchPairingEvent,
] = AppleDeviceEvent.members;

/** Request identity is resolved at the HTTP boundary, not threaded per call. */
type RequestScope = AppleRequestIdentity | AppleMdmOrigin | HttpClient.HttpClient;

/**
 * Device check-ins and the command-result transaction.
 *
 * Managing a device requires a management backend; it does not require trust
 * anchors, DDM storage, the asset store or profile configuration.
 */
export class AppleCheckin extends Context.Service<AppleCheckin, AppleCheckin.Service>()(
  "@mattrax/dm-apple/AppleCheckin",
) {
  static readonly make = (backend: ManagementBackend.Service): AppleCheckin.Service => {
    const channelScope = (
      channel: ReturnType<typeof resolveCheckinChannel>,
    ): Effect.Effect<CheckinScope | null, never, RequestScope> =>
      channel ? appleCheckinScope(channel) : Effect.succeed(null);

    const handleAuthenticate = (
      auth: AuthenticatePlist,
      watchPairing?: { readonly phoneUdid: string; readonly watchUdid: string },
    ): Effect.Effect<AppleDeviceEventResult | void, MdmError, RequestScope | HttpClient.HttpClient> =>
      Effect.gen(function* () {
        const scope = yield* channelScope(resolveCheckinChannel(auth));

        if (!Predicate.isTagged(scope, "device"))
          return yield* Effect.fail(
            new MdmError({ message: "Authenticate has no device identifier" }),
          );

        return yield* backend
          .appleDeviceEvent(
            scope,
            AuthenticateEvent.make({
              serialNumber: auth.SerialNumber,
              model: auth.Model ?? auth.ModelName ?? auth.ProductName,
              osVersion: auth.OSVersion,
              enrollmentId: auth.EnrollmentID,
              // `UDID` is forbidden for an Apple User Enrollment, which reports
              // the per-enrollment identifier instead. The distinction decides
              // how the device and its (mandatory) user are displayed and managed.
              enrollmentMode: auth.UDID ? "device" : "user",
              watchPairing,
            }),
          )
          .pipe(
            // `Authenticate` is the first transaction of enrollment, so this
            // span is the enrollment's backend time.
            Effect.withSpan("mdm.apple.backend.enroll", { kind: "client" }),
            Effect.catchTag("ManagementNotSupported", () => Effect.void),
            Effect.mapError(toMdmError("Failed to send Authenticate event")),
          );
      });

    /**
     * Apple Watch pairing token request. The token is minted by the
     * management backend after it confirms the requesting phone is an enrolled
     * Apple device; this layer only validates the wire request.
     */
    const handleGetToken = (
      token: GetTokenPlist,
    ): Effect.Effect<
      { readonly tokenData: string } | null,
      MdmError,
      RequestScope | HttpClient.HttpClient
    > =>
      Effect.gen(function* () {
        if (token.TokenServiceType !== "com.apple.watch.pairing") return null;

        const parameters = token.TokenParameters;
        const securityToken = parameters?.SecurityToken?.trim();
        const phoneUdid = parameters?.PhoneUDID?.trim();
        const watchUdid = parameters?.WatchUDID?.trim();

        if (!securityToken || !phoneUdid || !watchUdid)
          return yield* Effect.fail(
            new MdmError({
              message:
                "Apple Watch pairing requires SecurityToken, PhoneUDID and WatchUDID on the iPhone.",
            }),
          );

        const scope = yield* channelScope(resolveCheckinChannel(token));

        if (!Predicate.isTagged(scope, "device"))
          return yield* Effect.fail(
            new MdmError({ message: "Apple Watch pairing requires the iPhone device channel." }),
          );

        const result = yield* backend
          .appleDeviceEvent(
            scope,
            WatchPairingEvent.make({
              phoneUdid,
              watchUdid,
              securityToken,
            }),
          )
          .pipe(Effect.mapError(toMdmError("Failed to issue an Apple Watch pairing token")));

        if (!result?.pairingToken)
          return yield* Effect.fail(
            new MdmError({
              message:
                "The iPhone is not eligible for Apple Watch pairing. Enrol and supervise the iPhone first.",
            }),
          );

        return { tokenData: result.pairingToken };
      });

    const handleUserAuthenticate = (
      auth: UserAuthenticatePlist,
    ): Effect.Effect<
      { readonly digestChallenge?: string; readonly authToken?: string } | null,
      MdmError,
      RequestScope | HttpClient.HttpClient
    > =>
      Effect.gen(function* () {
        // Mattrax never asks for a password: the first transaction answers with
        // an empty DigestChallenge, which Apple defines as "no AuthToken is
        // required". A digest can therefore only be an unsolicited reply from a
        // stale challenge; Apple requires an empty AuthToken (not a 410) so the
        // client ends the handshake instead of retrying.
        if (auth.DigestResponse !== undefined) return { authToken: "" };

        const scope = yield* channelScope(resolveCheckinChannel(auth));

        if (!Predicate.isTagged(scope, "user"))
          return yield* new MdmError({ message: "UserAuthenticate has no user identifier" });

        // A 410 tells the client to stop managing this user for the whole login
        // session. Only unknown/unenrolled devices, or a device that the tenant
        // has not bound to this user, reach that branch.
        const managed = yield* backend
          .appleDeviceEvent(scope, UserAuthenticateEvent.make({}))
          .pipe(
            Effect.as(true),
            Effect.catchTag("UnknownDevice", () => Effect.succeed(false)),
            Effect.catchTag("ManagementNotSupported", () => Effect.succeed(false)),
            Effect.mapError(toMdmError("Failed to send UserAuthenticate event")),
          );

        return managed ? { digestChallenge: "" } : null;
      });

    const handleTokenUpdate = (
      update: TokenUpdatePlist,
    ): Effect.Effect<void, MdmError, RequestScope | HttpClient.HttpClient> =>
      Effect.gen(function* () {
        const channel = resolveCheckinChannel(update);

        if (!channel)
          return yield* Effect.fail(
            new MdmError({ message: "TokenUpdate has no device identifier" }),
          );

        const scope = yield* channelScope(channel);

        if (!scope)
          return yield* Effect.fail(new MdmError({ message: "TokenUpdate has no device scope" }));

        const pushToken = base64ToHex(update.Token);

        return yield* backend
          .appleDeviceEvent(
            scope,
            TokenUpdateEvent.make({
              pushToken,
              pushMagic: update.PushMagic,
              topic: update.Topic,
              channel: channel.kind === "user" ? "user" : "device",
              userId: channel.kind === "user" ? channel.userId : undefined,
              unlockToken: update.UnlockToken,
              enrollmentId: update.EnrollmentID,
              awaitingConfiguration: update.AwaitingConfiguration,
              userShortName: update.UserShortName,
              userLongName: update.UserLongName,
            }),
          )
          .pipe(
            // A device token for an unknown UDID is ignored: the device identity
            // is already checked by the caller. A user channel, however, must
            // belong to a user this device authenticated; silently accepting it
            // would let any managed device register an arbitrary user's push
            // channel.
            Effect.catchTag("UnknownDevice", () =>
              channel.kind === "user"
                ? Effect.fail(
                    new MdmError({ message: "User channel is not authenticated for this device" }),
                  )
                : Effect.void,
            ),
            Effect.mapError(toMdmError("Failed to send TokenUpdate event")),
          );
      });

    const handleCheckOut = (
      checkout: CheckOutPlist,
    ): Effect.Effect<void, MdmError, RequestScope | HttpClient.HttpClient> =>
      Effect.gen(function* () {
        const channel = resolveCheckinChannel(checkout);

        if (!channel)
          return yield* Effect.fail(new MdmError({ message: "CheckOut has no device identifier" }));

        const scope = yield* channelScope(channel);

        if (!scope)
          return yield* Effect.fail(new MdmError({ message: "CheckOut has no device scope" }));

        return yield* backend
          .appleDeviceEvent(
            scope,
            CheckOutEvent.make({ userId: channel.kind === "user" ? channel.userId : undefined }),
          )
          .pipe(
            Effect.catchTag("ManagementNotSupported", () => Effect.void),
            Effect.catchTag("UnknownDevice", () => Effect.void),
            Effect.mapError(toMdmError("Failed to send CheckOut event")),
          );
      });

    /** Result keys defined by the command-result envelope, not a command answer. */
    const COMMAND_RESULT_ENVELOPE_KEYS = new Set([
      "UDID",
      "EnrollmentID",
      "UserID",
      "EnrollmentUserID",
      "UserShortName",
      "UserLongName",
      "Status",
      "CommandUUID",
      "Command",
      "QueryResponses",
      "ErrorChain",
    ]);

    const handleCommandResult = (
      result: CommandResultPlist,
    ): Effect.Effect<void, MdmError, RequestScope | HttpClient.HttpClient> =>
      Effect.gen(function* () {
        const channel = resolveCheckinChannel(result);

        if (!channel)
          return yield* Effect.fail(
            new MdmError({ message: "Command result has no device identifier" }),
          );

        const scope = yield* channelScope(channel);

        if (!scope)
          return yield* Effect.fail(
            new MdmError({ message: "Command result has no device scope" }),
          );

        const detail = result.ErrorChain
          ? result.ErrorChain.map((e) => `${e.ErrorDomain ?? ""}:${e.ErrorCode}`).join(", ")
          : undefined;

        if (!result.CommandUUID) return;

        // `UserList` and `DeviceLocation` put their payload at the top level,
        // while most commands use `QueryResponses`. Keep both available to the
        // parser.
        const topLevelResponses = Object.fromEntries(
          Object.entries(result).filter(([key]) => !COMMAND_RESULT_ENVELOPE_KEYS.has(key)),
        );

        const queryResponses =
          result.QueryResponses || Object.keys(topLevelResponses).length > 0
            ? { ...result.QueryResponses, ...topLevelResponses }
            : undefined;

        return yield* backend
          .appleDeviceEvent(
            scope,
            CommandResultEvent.make({
              commandUUID: result.CommandUUID,
              status: result.Status,
              errorDetail: detail,
              queryResponses,
            }),
          )
          .pipe(
            Effect.catchTag("ManagementNotSupported", () => Effect.void),
            Effect.catchTag("UnknownDevice", () => Effect.void),
            Effect.mapError(toMdmError("Failed to send CommandResult event")),
          );
      });

    /** Command payload keys Apple requires as plist `<data>` rather than `<string>`. */
    const DATA_PAYLOAD_KEYS: ReadonlyMap<string, ReadonlyArray<string>> = new Map([
      ["ClearPasscode", ["UnlockToken"]],
      // The `.mobileconfig` bytes are a data field; a string is rejected.
      ["InstallProfile", ["Payload"]],
      // DER certificate the replacement personal recovery key is wrapped for.
      ["RotateFileVaultKey", ["ReplyEncryptionCertificate"]],
      // A managed local admin's password hash is a binary plist `<data>` value.
      ["AccountConfiguration", ["AutoSetupAdminAccounts.0.passwordHash"]],
      // Rotating the managed local admin uses the same binary hash shape.
      ["SetAutoAdminPassword", ["passwordHash"]],
      // Return to Service carries the Wi-Fi/MDM profile and bootstrap token as
      // data values. A JSON payload has no byte type, so they are base64 in the
      // queue and decoded when the command plist is built.
      [
        "EraseDevice",
        [
          "ReturnToService.WiFiProfileData",
          "ReturnToService.MDMProfileData",
          "ReturnToService.BootstrapToken",
        ],
      ],
    ]);

    /**
     * Replace base64 strings at dotted paths with plist `<data>` bytes. Array
     * indices are supported (`AutoSetupAdminAccounts.0.passwordHash`); paths
     * that do not exist are left alone so an optional key stays absent. A path
     * resolves to a single value, so only that value is copied.
     */
    const setDataAt = (value: PlistValue, parts: ReadonlyArray<string>): PlistValue => {
      const [head, ...rest] = parts;

      if (head === undefined)
        return Schema.is(Schema.String)(value)
          ? Uint8Array.from(atob(value), (char) => char.charCodeAt(0))
          : value;

      if (Schema.is(PlistDictionary)(value)) {
        if (!(head in value)) return value;

        // SAFETY: the predicate above proves `value` is a string-keyed record,
        // so copying it into a mutable record cannot change the value's shape.
        const copy = Object.assign({} as Record<string, PlistValue>, value);

        copy[head] = setDataAt(value[head], rest);

        return copy;
      }

      if (Array.isArray(value)) {
        const index = Number(head);

        if (!Number.isInteger(index) || index < 0 || index >= value.length) return value;
        const copy = [...value];

        copy[index] = setDataAt(copy[index], rest);

        return copy;
      }

      return value;
    };

    const decodeDataPaths = (payload: PlistValue, paths: ReadonlyArray<string>): PlistValue =>
      paths.reduce((current, path) => setDataAt(current, path.split(".")), payload);

    const handleCheckin = (
      scope: CheckinScope,
    ): Effect.Effect<
      { commandUUID: string; requestType: string; payload: PlistValue } | null,
      MdmError | DeviceUnenrolled,
      HttpClient.HttpClient
    > =>
      Effect.gen(function* () {
        const manifest = yield* backend.appleManagementCheckin(scope).pipe(
          // The management backend call gets its own span so a slow check-in can
          // be split into protocol, backend and SQL time without guessing.
          Effect.withSpan("mdm.apple.backend.checkin", { kind: "client" }),
          // Unknown devices must receive Apple's 410 Gone so they stop checking
          // in and remove the (now meaningless) management profile. An Idle 200
          // would leave a deleted or unenrolled device polling forever.
          Effect.catchTag("UnknownDevice", () => Effect.fail(new DeviceUnenrolled())),
          Effect.catchTag("ServerInitiatedUnenrollment", () => Effect.fail(new DeviceUnenrolled())),
          Effect.mapError((error) =>
            error instanceof DeviceUnenrolled
              ? error
              : new MdmError({ message: "Management backend checkin failed" }),
          ),
        );

        if (Predicate.isTagged(manifest, "Idle")) return null;

        if (Predicate.isTagged(manifest, "Command")) {
          let payload = Schema.is(PlistValue)(manifest.payload) ? manifest.payload : null;

          // Command payloads are stored as JSON, which has no byte type. Apple
          // expects `<data>` for these keys, so a base64 string is decoded here
          // (the same place the plist is built) rather than in the command queue.
          const dataPaths = DATA_PAYLOAD_KEYS.get(manifest.requestType) ?? [];

          if (payload && dataPaths.length > 0 && Schema.is(PlistDictionary)(payload))
            payload = decodeDataPaths(payload, dataPaths);

          return {
            commandUUID: manifest.commandUUID,
            requestType: manifest.requestType,
            payload: payload ?? {},
          };
        }

        if (!Predicate.isTagged(manifest, "DdmSync")) return null;

        const uuid = yield* deterministicUuid(`dcm:${scope.udid}:${manifest.serverToken}`);

        return { commandUUID: uuid, requestType: "DeclarativeManagement", payload: {} };
      });

    const handleSetBootstrapToken = (
      token: string,
      udid?: string,
    ): Effect.Effect<void, MdmError, RequestScope | HttpClient.HttpClient> =>
      Effect.gen(function* () {
        if (!udid) return yield* new MdmError({ message: "Bootstrap token has no UDID" });

        // A UDID in the plist is caller-supplied. Bind the escrow write to the
        // certificate presented on this connection so one enrolled device
        // cannot overwrite another device's bootstrap token.
        const scope = yield* appleCheckinScope({ kind: "device", deviceIdentifier: udid });

        yield* backend.appleDeviceEvent(scope, BootstrapTokenEvent.make({ token })).pipe(
          Effect.catchTag("ManagementNotSupported", () => Effect.void),
          Effect.catchTag("UnknownDevice", () => Effect.void),
          Effect.mapError(toMdmError("Failed to set bootstrap token")),
        );
      });

    const handleGetBootstrapToken = (
      udid?: string,
    ): Effect.Effect<string | null, MdmError, RequestScope | HttpClient.HttpClient> =>
      Effect.gen(function* () {
        if (!udid) return null;

        // Same binding as the write path: a claimed UDID must match the
        // certificate on this connection before its escrowed token is returned.
        const scope = yield* appleCheckinScope({ kind: "device", deviceIdentifier: udid });

        return yield* backend.getAppleBootstrapToken(scope).pipe(
          Effect.catchTag("ManagementNotSupported", () => Effect.succeed(null)),
          Effect.catchTag("UnknownDevice", () => Effect.succeed(null)),
          Effect.mapError(toMdmError("Failed to get bootstrap token")),
        );
      });

    const handleReturnToService = (
      scope: CheckinScope,
    ): Effect.Effect<AppleReturnToServiceConfiguration, MdmError, HttpClient.HttpClient> =>
      backend.appleReturnToServiceConfiguration(scope).pipe(
        Effect.catchTag("ManagementNotSupported", () =>
          Effect.succeed({ enabled: false, reason: "Return to service is not supported" }),
        ),
        Effect.catchTag("UnknownDevice", () =>
          Effect.fail(new MdmError({ message: "Unknown device" })),
        ),
        Effect.mapError(toMdmError("Failed to build the return-to-service configuration")),
      );

    const handleStatusReport = (
      scope: CheckinScope,
      report: DDMStatusReport,
    ): Effect.Effect<void, MdmError, HttpClient.HttpClient> =>
      backend
        .appleDeviceEvent(
          scope,
          DeclarationStatusEvent.make({
            statusItems: report.StatusItems,
            errors: report.Errors?.map((e) => ({
              statusItem: e.StatusItem,
              reasons: e.Reasons?.map((r) => ({
                code: r.Code,
                description: r.Description,
                details: r.Details,
              })),
            })),
          }),
        )
        .pipe(
          Effect.catchTag("ManagementNotSupported", () => Effect.void),
          Effect.catchTag("UnknownDevice", () => Effect.void),
          Effect.mapError(toMdmError("Failed to send DeclarationStatus event")),
        );

    return AppleCheckin.of({
      handleAuthenticate,
      handleGetToken,
      handleUserAuthenticate,
      handleTokenUpdate,
      handleCheckOut,
      handleCommandResult,
      handleSetBootstrapToken,
      handleGetBootstrapToken,
      handleReturnToService,
      handleStatusReport,
      handleCheckin,
    });
  };

  static readonly layer = Layer.effect(
    AppleCheckin,
    Effect.gen(function* () {
      const backend = yield* ManagementBackend;

      return AppleCheckin.make(backend);
    }),
  );
}

export declare namespace AppleCheckin {
  export type Service = {
    readonly handleAuthenticate: (
      auth: AuthenticatePlist,
      watchPairing?: { readonly phoneUdid: string; readonly watchUdid: string },
    ) => Effect.Effect<
      AppleDeviceEventResult | void,
      MdmError,
      AppleRequestIdentity | AppleMdmOrigin | HttpClient.HttpClient
    >;
    /** Exchange an Apple Watch pairing request for the phone-bound token. */
    readonly handleGetToken: (
      token: GetTokenPlist,
    ) => Effect.Effect<
      { readonly tokenData: string } | null,
      MdmError,
      AppleRequestIdentity | AppleMdmOrigin | HttpClient.HttpClient
    >;
    /**
     * Handle macOS's two-transaction user-channel authentication.
     *
     * `null` means the device or user is not managed, which the route turns
     * into Apple's 410 so the client stops asking for that user. A returned
     * dictionary is the plist body of the 200 response.
     */
    readonly handleUserAuthenticate: (
      auth: UserAuthenticatePlist,
    ) => Effect.Effect<
      { readonly digestChallenge?: string; readonly authToken?: string } | null,
      MdmError,
      AppleRequestIdentity | AppleMdmOrigin | HttpClient.HttpClient
    >;
    readonly handleTokenUpdate: (
      update: TokenUpdatePlist,
    ) => Effect.Effect<void, MdmError, AppleRequestIdentity | AppleMdmOrigin | HttpClient.HttpClient>;
    readonly handleCheckOut: (
      checkout: CheckOutPlist,
    ) => Effect.Effect<void, MdmError, AppleRequestIdentity | AppleMdmOrigin | HttpClient.HttpClient>;
    readonly handleCommandResult: (
      result: CommandResultPlist,
    ) => Effect.Effect<void, MdmError, AppleRequestIdentity | AppleMdmOrigin | HttpClient.HttpClient>;
    readonly handleSetBootstrapToken: (
      token: string,
      udid?: string,
    ) => Effect.Effect<void, MdmError, AppleRequestIdentity | AppleMdmOrigin | HttpClient.HttpClient>;
    readonly handleGetBootstrapToken: (
      udid?: string,
    ) => Effect.Effect<string | null, MdmError, AppleRequestIdentity | AppleMdmOrigin | HttpClient.HttpClient>;
    readonly handleReturnToService: (
      scope: CheckinScope,
    ) => Effect.Effect<AppleReturnToServiceConfiguration, MdmError, HttpClient.HttpClient>;
    readonly handleStatusReport: (
      scope: CheckinScope,
      report: DDMStatusReport,
    ) => Effect.Effect<void, MdmError, HttpClient.HttpClient>;
    readonly handleCheckin: (
      scope: CheckinScope,
    ) => Effect.Effect<
      { commandUUID: string; requestType: string; payload: PlistValue } | null,
      MdmError | DeviceUnenrolled,
      HttpClient.HttpClient
    >;
  };
}
