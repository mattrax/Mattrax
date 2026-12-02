import { Effect, Exit, Option, Schema } from "effect";
import { parsePlist, serializePlist } from "@mattrax/plist";
import { certificateDer, describeScepCa, extractCmsSignedContent } from "@mattrax/scep";
import {
  configurationAssetIdentifier,
  configurationDeclarationIdentifier,
  isLegacyKind,
  parseConfigurationKind,
} from "@mattrax/mdm-core";
import type { PolicyConfigurationRow } from "@mattrax/mdm-core";
import {
  appleAssetTokenEpoch,
  appleAssetTokenExpiresAt,
  isApplePackageUpload,
  signAppleAssetToken,
  signAppleProfileToken,
  verifyAppleAssetToken,
} from "@mattrax/dm-apple";
import type { VerifiedAppleAssetToken } from "@mattrax/dm-apple";
import {
  APPLE_LOCK_SCREEN_MESSAGE_CONFIGURATION_KIND,
  APPLE_LOCK_SCREEN_MESSAGE_MAX_LENGTH,
  appProtectionConfigurationProblem,
  appleAppProtectionPayload,
  AppleMailConfiguration,
  WindowsUpdateSettingsSchema,
  PkcsCertificateConfiguration,
  PfxCertificateConfiguration,
  APPLE_SOFTWARE_UPDATE_ENFORCEMENT_TYPE,
  appleSoftwareUpdateEnforcementDeclaration,
  certificateKindPlatformSupport,
  isIdentityCertificateKind,
  normalizeAppleLockScreenMessage,
  parseAppleLockScreenMessageConfiguration,
  parseOsUpdateConfiguration,
  parseScriptConfigurationKind,
  osPolicyRuleFromConfiguration,
  parseWindowsLapsPolicy,
  windowsLapsPolicyProblem,
  windowsUpdatePayloadProblem,
  windowsUpdatePolicyProblem,
  windowsUpdateSettingsFromPayload,
} from "@mattrax/enterprise-domain";
import { isAppleCertificateKind } from "@mattrax/mdm-core";
import { isPlistObject, plistText } from "@mattrax/mdm-core";
import type { PlistObject } from "@mattrax/mdm-core";
import type { PolicyCertificateMaterial } from "@mattrax/mdm-core";

type MutablePlistObject = { -readonly [K in keyof PlistObject]: PlistObject[K] };

/**
 * Apple policy compiler for the enterprise management backend.
 *
 * Behaviour is ported from mttx's `mx-policy` crate:
 *   - legacy configuration kinds become `com.apple.configuration.legacy`
 *     declarations pointing at a signed `.mobileconfig` URL
 *   - certificate configurations become a credential asset plus a
 *     `com.apple.configuration.security.certificate` declaration
 *   - custom declarations pass through with the operator-supplied kind
 */

export type DeclarationContext = {
  readonly origin: string;
  /** Empty string is allowed so local development still produces stable URLs. */
  readonly authSecret: string;
  readonly deviceToken: string;
  /** Stable internal device id used to bind expiring asset links. */
  readonly deviceId: string;
  /** Injectable clock for deterministic URLs and tokens in tests. */
  readonly now?: number;
  /** Apple family, used to omit settings an OS does not support. */
  readonly osFamily?: string | null;
};

/**
 * Declaration types Apple documents with `user` in their macOS allowed scopes.
 * Derived from the `declarative/declarations` schema in
 * apple/device-management. Kept explicit: a declaration type is only accepted
 * for the user channel when Apple says the user channel supports it.
 */
const USER_SCOPED_DECLARATIONS = new Set([
  "com.apple.configuration.accessibility.settings",
  "com.apple.configuration.account.caldav",
  "com.apple.configuration.account.carddav",
  "com.apple.configuration.account.exchange",
  "com.apple.configuration.account.google",
  "com.apple.configuration.account.ldap",
  "com.apple.configuration.account.mail",
  "com.apple.configuration.account.settings",
  "com.apple.configuration.account.subscribed-calendar",
  "com.apple.configuration.app.managed",
  "com.apple.configuration.app.settings",
  "com.apple.configuration.extensible-sso",
  "com.apple.configuration.intelligence.settings",
  "com.apple.configuration.keyboard.settings",
  "com.apple.configuration.legacy",
  "com.apple.configuration.legacy.interactive",
  "com.apple.configuration.management.status-subscriptions",
  "com.apple.configuration.math.settings",
  "com.apple.configuration.network.relay",
  "com.apple.configuration.network.vpn.ikev2",
  "com.apple.configuration.passcode.settings",
  "com.apple.configuration.safari.bookmarks",
  "com.apple.configuration.safari.extensions.settings",
  "com.apple.configuration.safari.settings",
  "com.apple.configuration.screensharing.connection",
  "com.apple.configuration.screensharing.connection.group",
  "com.apple.configuration.security.certificate",
  "com.apple.configuration.security.identity",
  "com.apple.configuration.security.passkey.attestation",
  "com.apple.configuration.siri.settings",
]);

const encoder = new TextEncoder();

const trimTrailingSlash = (value: string) => value.replace(/\/+$/, "");

export type CompiledDeclaration = {
  readonly Type: string;
  readonly Identifier: string;
  readonly ServerToken: string;
  readonly Payload: Schema.JsonObject;
};

export type AppleApplicationSource = "upload" | "manifest" | "store";

/**
 * An app a policy installs, either by referencing a catalogue entry or by
 * carrying the metadata for a `.pkg` uploaded against the policy itself.
 */
export type AppleApplicationConfiguration = {
  readonly type: "catalogue" | "inline";
  /** Present for `catalogue`: the tenant's application row id. */
  readonly applicationId?: string;
  readonly source: AppleApplicationSource;
  readonly bundleId: string;
  readonly version?: string;
  readonly title?: string;
  /** Policy-scoped upload (`uploadPolicyApplication`) digest. */
  readonly sha256?: string;
  readonly fileName?: string;
  readonly contentType?: string;
  readonly manifestUrl?: string;
  readonly storeId?: string;
  /** Managed app configuration handed to the install command. */
  readonly configuration?: Schema.JsonObject;
  readonly managementFlags?: number;
};

type MutableAppleApplicationConfiguration = {
  -readonly [K in keyof AppleApplicationConfiguration]: AppleApplicationConfiguration[K];
};

const applicationSourceOf = (record: Schema.JsonObject): AppleApplicationSource | undefined => {
  const explicit = record.source;

  if (explicit === "upload" || explicit === "manifest" || explicit === "store") return explicit;

  if (explicit !== undefined) return undefined;

  if (Schema.is(Schema.String)(record.storeId) && record.storeId.trim()) return "store";

  if (Schema.is(Schema.String)(record.manifestUrl) && record.manifestUrl.trim()) return "manifest";

  if (Schema.is(Schema.String)(record.sha256) && record.sha256.trim()) return "upload";

  return undefined;
};

const isHttpsUrl = (value: string): boolean => {
  try {
    return new URL(value).protocol === "https:";
  } catch {
    return false;
  }
};

/**
 * Parse and structurally validate a `mttx.apple.application.<id>` payload.
 *
 * DB-backed checks (does the referenced catalogue row belong to the tenant?)
 * live in the handler that has the tenant context. This function only accepts
 * shapes a device can actually install, so a stored configuration cannot fail
 * silently at delivery time.
 */
export const parseAppleApplicationConfiguration = (
  data: Schema.Json | undefined,
): AppleApplicationConfiguration | null => {
  const record = asRecord(data);

  if (!record) return null;

  const applicationId = record.applicationId;

  if (applicationId !== undefined) {
    if (!Schema.is(Schema.String)(applicationId) || !applicationId.trim()) return null;

    const configuration = record.configuration;

    if (configuration !== undefined && !isJsonObject(configuration)) return null;

    return {
      type: "catalogue",
      applicationId: applicationId.trim(),
      source: "manifest",
      bundleId: "",
      configuration: isJsonObject(configuration) ? configuration : undefined,
    };
  }

  const source = applicationSourceOf(record);

  if (!source) return null;
  const bundleId = record.bundleId;

  if (!Schema.is(Schema.String)(bundleId) || !bundleId.trim()) return null;
  const version = record.version;
  const title = record.title;
  const configuration = record.configuration;

  if (configuration !== undefined && !isJsonObject(configuration)) return null;
  const managementFlags = record.managementFlags;

  if (
    managementFlags !== undefined &&
    (!Schema.is(Schema.Number)(managementFlags) || managementFlags !== 1)
  )
    return null;

  const result: MutableAppleApplicationConfiguration = {
    type: "inline",
    source,
    bundleId: bundleId.trim(),
  };

  if (Schema.is(Schema.String)(title) && title.trim()) result.title = title.trim();

  if (isJsonObject(configuration)) result.configuration = configuration;

  if (managementFlags === 1) result.managementFlags = 1;

  if (Schema.is(Schema.String)(version) && version.trim()) result.version = version.trim();

  if (source === "upload") {
    const sha256 = record.sha256;
    const fileName = record.fileName;
    const contentType = record.contentType;

    if (!Schema.is(Schema.String)(sha256) || !/^[a-f0-9]{64}$/i.test(sha256)) return null;

    if (!Schema.is(Schema.String)(fileName) || !fileName.trim()) return null;

    if (!result.version) return null;

    if (
      !isApplePackageUpload({
        fileName,
        contentType: Schema.is(Schema.String)(contentType) ? contentType : undefined,
      })
    )
      return null;

    result.sha256 = sha256.toLowerCase();
    result.fileName = fileName.trim();

    if (Schema.is(Schema.String)(contentType) && contentType.trim())
      result.contentType = contentType.trim();

    return result;
  }

  if (source === "manifest") {
    const manifestUrl = record.manifestUrl;

    if (!Schema.is(Schema.String)(manifestUrl) || !isHttpsUrl(manifestUrl.trim())) return null;

    if (!result.version) return null;

    result.manifestUrl = manifestUrl.trim();

    return result;
  }

  const storeId = record.storeId;

  if (!Schema.is(Schema.String)(storeId) || !/^\d+$/.test(storeId.trim())) return null;

  result.storeId = storeId.trim();

  if (!result.version) result.version = "0";

  return result;
};

const isJsonObject = Schema.is(Schema.JsonObject);

const JsonArray = Schema.Array(Schema.Json);

const decodeBase64 = (value: string): Uint8Array => {
  const cleaned = value.replaceAll(/\s/g, "");
  const binary = atob(cleaned);

  return Uint8Array.from(binary, (char) => char.charCodeAt(0));
};

const sha256Hex = async (value: string | Uint8Array): Promise<string> => {
  const bytes = Schema.is(Schema.String)(value) ? encoder.encode(value) : value;
  // SAFETY: WebCrypto accepts Uint8Array as a BufferSource; the TypeScript DOM
  // libs model the buffer backing separately from the view.
  const digest = await crypto.subtle.digest("SHA-256", bytes as BufferSource);

  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("");
};

const bytesToBase64 = (bytes: Uint8Array): string => {
  let binary = "";

  for (const byte of bytes) binary += String.fromCharCode(byte);

  return btoa(binary);
};

const asRecord = (value: Schema.Json | undefined): Schema.JsonObject | undefined =>
  isJsonObject(value) ? value : undefined;

/** Signed profiles are CMS/PKCS#7 DER or PEM with an embedded plist. */
const isSignedMobileconfig = (bytes: Uint8Array, text: string): boolean => {
  const pem = /-----BEGIN (?:PKCS7|CMS)-----/.test(text);

  const der =
    bytes.length > 3 &&
    bytes[0] === 0x30 &&
    (bytes[1] === 0x82 || bytes[1] === 0x81 || bytes[1] === 0x80);

  const embedded = text.includes("<plist") || text.includes("<?xml");

  return (pem || der) && embedded;
};

const payloadsFromMobileconfig = (root: PlistObject): Array<PlistObject> => {
  const content = root.PayloadContent;

  if (Array.isArray(content)) return content.filter(isPlistObject);

  if (isPlistObject(content)) return [content];

  return [];
};

/** One payload inside a `.mobileconfig`, after CMS unwrapping when signed. */
export type MobileconfigPayload = {
  readonly type: string;
  readonly uuid: string | null;
  readonly identifier: string | null;
  /** DER of the certificate carried by a `com.apple.security.pkcs1` payload. */
  readonly certificateDer: Uint8Array | null;
};

export type MobileconfigInspection = {
  readonly form: "plist" | "signed-cms";
  /** Root `PayloadIdentifier`, when present. */
  readonly identifier: string | null;
  /** The decoded plist. Signed profiles are inspected but never rewritten. */
  readonly plist: PlistObject;
  readonly payloads: ReadonlyArray<MobileconfigPayload>;
};

const certificateDerFromPayload = (payload: PlistObject): Uint8Array | null => {
  const content = payload.PayloadContent;

  if (content instanceof Uint8Array) return content;

  if (content instanceof ArrayBuffer) return new Uint8Array(content);

  if (Schema.is(Schema.String)(content)) {
    try {
      return decodeBase64(content);
    } catch {
      return null;
    }
  }

  // fast-plist decodes some `<data>` values into a number array.
  if (Array.isArray(content)) {
    const bytes = content.filter((entry): entry is number => Schema.is(Schema.Number)(entry));

    return bytes.length === content.length ? Uint8Array.from(bytes) : null;
  }

  return null;
};

/**
 * Decode a `.mobileconfig`, including the CMS SignedData wrapper Apple accepts
 * (and the designer produces for signed profiles). The payload list is what OS
 * scoping and FileVault escrow validation need.
 */
export const inspectMobileconfig = async (
  bytes: Uint8Array,
): Promise<MobileconfigInspection | null> => {
  const text = new TextDecoder().decode(bytes);
  let form: MobileconfigInspection["form"] = "plist";
  let plistTextValue = text;

  if (!text.includes("<plist") && !text.includes("<?xml")) {
    if (bytes.length < 4 || bytes[0] !== 0x30) return null;

    try {
      const inner = await extractCmsSignedContent(bytes);

      plistTextValue = new TextDecoder().decode(inner);
      form = "signed-cms";
    } catch {
      return null;
    }
  }

  const parsed = await Effect.runPromise(Effect.exit(parsePlist(plistTextValue)));

  if (Exit.isFailure(parsed) || !isPlistObject(parsed.value)) return null;
  const plist = parsed.value;

  const payloads = payloadsFromMobileconfig(plist).flatMap((payload) => {
    const type = plistText(payload.PayloadType);

    if (!type) return [];

    const certificateDer =
      type === "com.apple.security.pkcs1" ? certificateDerFromPayload(payload) : null;

    return [
      {
        type,
        uuid: plistText(payload.PayloadUUID) ?? null,
        identifier: plistText(payload.PayloadIdentifier) ?? null,
        certificateDer,
      },
    ];
  });

  return {
    form,
    identifier: plistText(plist.PayloadIdentifier) ?? null,
    plist,
    payloads,
  };
};

/** Payload/declaration types a configuration delivers, when they are known. */
export const configurationPayloadTypes = async (
  kind: string,
  data: Schema.Json,
): Promise<ReadonlyArray<string>> => {
  const parsed = parseConfigurationKind(kind);
  const record = asRecord(data);

  switch (parsed.type) {
    case "device":
      return ["com.apple.applicationaccess"];
    case "custom": {
      const content = record?.content;

      if (!Schema.is(Schema.String)(content)) return [];

      let bytes: Uint8Array;

      try {
        bytes = decodeBase64(content);
      } catch {
        return [];
      }

      const inspection = await inspectMobileconfig(bytes);

      return inspection?.payloads.map((payload) => payload.type) ?? [];
    }

    case "lockScreenMessage":
      return ["com.apple.shareddeviceconfiguration"];
    case "appProtection":
      return appleAppProtectionPayload(record) ? ["com.apple.applicationaccess"] : [];
    case "certificate":
      return ["com.apple.configuration.security.certificate"];
    case "declaration": {
      const declarationKind = record?.kind;

      return Schema.is(Schema.String)(declarationKind) ? [declarationKind] : [];
    }

    default:
      return [];
  }
};

const ESCROW_PAYLOAD_TYPE = "com.apple.security.FDERecoveryKeyEscrow";

const ESCROW_CERTIFICATE_PAYLOAD_TYPE = "com.apple.security.pkcs1";

/**
 * Check a policy configuration that escrows FileVault recovery keys.
 *
 * Mattrax can only unwrap a key it holds the private key for, so a profile that
 * pins another certificate is rejected instead of storing ciphertext that the
 * product presents as a usable recovery key. A profile without a resolvable
 * `EncryptCertPayloadUUID` certificate is accepted: delivery injects the
 * tenant's escrow certificate under that UUID.
 */
export const validateEscrowConfiguration = async (
  inspection: MobileconfigInspection,
  escrow: {
    readonly certificateFingerprintSha256?: string | null;
  },
): Promise<string | null> => {
  const escrowPayload = inspection.plist;

  if (!inspection.payloads.some((payload) => payload.type === ESCROW_PAYLOAD_TYPE)) return null;

  if (!escrow.certificateFingerprintSha256)
    return "This profile escrows FileVault recovery keys, but this tenant has no FileVault escrow key. Generate one in tenant settings first, otherwise Mattrax would store a key it cannot decrypt.";

  if (inspection.form !== "plist")
    return "This is a signed configuration profile that escrows FileVault recovery keys. Mattrax cannot replace the encryption certificate inside a signed profile; remove the signature or use an unsigned profile so the tenant escrow certificate can be installed.";

  const payloads = payloadsFromMobileconfig(escrowPayload);

  for (const payload of payloads) {
    if (plistText(payload.PayloadType) !== ESCROW_PAYLOAD_TYPE) continue;
    const encryptCertificateUuid = plistText(payload.EncryptCertPayloadUUID);

    if (!encryptCertificateUuid) continue;

    const certificatePayload = payloads.find(
      (candidate) =>
        plistText(candidate.PayloadType) === ESCROW_CERTIFICATE_PAYLOAD_TYPE &&
        plistText(candidate.PayloadUUID) === encryptCertificateUuid,
    );

    if (!certificatePayload) continue;
    const der = certificateDerFromPayload(certificatePayload);

    if (!der) continue;
    const fingerprint = await sha256Hex(der);

    if (fingerprint !== escrow.certificateFingerprintSha256.toLowerCase())
      return "This profile encrypts the FileVault recovery key with a certificate Mattrax does not hold the private key for. Remove the certificate payload so the tenant escrow certificate can be used, or upload the matching key pair in tenant settings.";
  }

  return null;
};

/**
 * Validate a configuration before it is persisted. Anything that cannot be
 * deployed by an Apple device is rejected at patch time (rather than being
 * stored and silently ignored during declaration sync).
 */
const pemProblem = (kind: string, record: Record<string, Schema.Json>): string | null => {
  if (!Schema.is(Schema.String)(record.pem) || record.pem.length === 0)
    return `"${kind}" requires a PEM "pem" string`;

  const begins = record.pem.match(/-----BEGIN CERTIFICATE-----/g)?.length ?? 0;
  const ends = record.pem.match(/-----END CERTIFICATE-----/g)?.length ?? 0;

  if (begins !== 1 || ends !== 1) return `"${kind}.pem" must contain exactly one PEM certificate`;

  return null;
};

const certificateChannelProblem = (
  kind: string,
  record: Schema.JsonObject,
  scope: "device" | "user",
): string | null => {
  if (record.channel === undefined)
    return `"${kind}.channel" must be device or user (the policy scope determines it)`;

  if (record.channel !== "device" && record.channel !== "user")
    return `"${kind}.channel" must be device or user`;

  if (record.channel !== scope)
    return `"${kind}.channel" is "${record.channel}" but the configuration scope is "${scope}". Change the scope or re-save the configuration.`;

  return null;
};

/**
 * Validate a configuration before it is persisted. Anything that cannot be
 * deployed by an Apple device is rejected at patch time (rather than being
 * stored and silently ignored during declaration sync).
 */
export const validateConfiguration = (
  kind: string,
  data: Schema.Json,
  context: {
    /**
     * Tenant FileVault escrow certificate fingerprint, when the tenant has one.
     * Required to accept an `FDERecoveryKeyEscrow` profile Mattrax can unwrap.
     */
    readonly escrowCertificateFingerprintSha256?: string | null;
    /**
     * Delivery channel. Defaults to `device`. User scope is only accepted when
     * the payload or declaration actually supports it on the user channel.
     */
    readonly scope?: "device" | "user";
    /**
     * Every configuration kind being written in the same request. Mail S/MIME
     * and PKCS/PFX references are only valid when the referenced certificate
     * kind is stored on the same policy.
     */
    readonly configurationKinds?: ReadonlyArray<string>;
    /** Scope of every configuration kind on the policy, when known. */
    readonly configurationScopes?: Readonly<Record<string, "device" | "user">>;
  } = {},
): Effect.Effect<void, string> =>
  Effect.gen(function* () {
    const parsed = parseConfigurationKind(kind);
    const scope = context.scope ?? "device";

    switch (parsed.type) {
      case "unknown":
        return yield* Effect.fail(
          `Unknown configuration kind "${kind}". Supported kinds are mttx.apple.device, mttx.apple.custom.<id>, mttx.apple.certificate.<id>, mttx.apple.pkcs.<id>, mttx.apple.pfx.<id>, mttx.apple.mail.<id>, mttx.apple.declaration.<id>, mttx.apple.script.<id>, mttx.apple.osUpdate.<family>, mttx.appProtection, mttx.windows.custom.<id>, mttx.windows.laps, mttx.windows.update, mttx.windows.certificate.<id>, mttx.windows.pkcs.<id>, mttx.windows.pfx.<id>, mttx.windows.osUpdate, mttx.android.policy.<id>, mttx.android.certificate.<id> and mttx.android.osUpdate.`,
        );
      case "application": {
        if (scope === "user")
          return yield* Effect.fail(
            `"${kind}" can only be device-scoped: Apple user-channel application installs are not implemented.`,
          );
        const configuration = parseAppleApplicationConfiguration(data);

        if (!configuration)
          return yield* Effect.fail(
            `"${kind}" must reference an applicationId or describe an installable Apple app: either a policy-uploaded .pkg (source "upload" with sha256, fileName, bundleId and version), an HTTPS manifest (source "manifest" with manifestUrl, bundleId and version) or a numeric App Store id (source "store" with storeId).`,
          );

        return;
      }

      case "appProtection": {
        const problem = appProtectionConfigurationProblem(data, scope);

        if (problem) return yield* Effect.fail(problem);

        return;
      }

      case "windowsUpdate": {
        if (scope === "user")
          return yield* Effect.fail(
            `"${kind}" is a Windows update ring and cannot be user-scoped.`,
          );

        const payload = Option.getOrUndefined(
          Schema.decodeUnknownOption(WindowsUpdateSettingsSchema)(data),
        );

        if (!payload)
          return yield* Effect.fail(
            `"${kind}" must contain the full Windows update settings shape: quality and feature deferrals, deadlines and grace, driver mode, an optional feature target, pause dates and an optional expedited window.`,
          );

        const partialExpedite = windowsUpdatePayloadProblem(payload);

        if (partialExpedite) return yield* Effect.fail(`"${kind}": ${partialExpedite}`);

        const settings = windowsUpdateSettingsFromPayload(payload);

        if (!settings)
          return yield* Effect.fail(
            `"${kind}" contains an unparseable date. Clear the field or use a valid ISO timestamp.`,
          );

        const problem = windowsUpdatePolicyProblem(settings);

        if (problem) return yield* Effect.fail(`"${kind}": ${problem}`);

        return;
      }

      case "device": {
        if (scope === "user")
          return yield* Effect.fail(`"${kind}" is a device restriction and cannot be user-scoped.`);
        const record = asRecord(data);

        if (!record) return yield* Effect.fail(`"${kind}" must be an object`);

        if (record.camera !== undefined && !Schema.is(Schema.Boolean)(record.camera))
          return yield* Effect.fail(`"${kind}.camera" must be a boolean`);

        return;
      }

      case "script": {
        if (scope === "user")
          return yield* Effect.fail(
            `"${kind}" is delivered by the device channel and cannot be user-scoped.`,
          );

        const scriptId = parseScriptConfigurationKind(kind);

        if (!scriptId)
          return yield* Effect.fail(
            `"${kind}" must name a script, for example mttx.apple.script.<scriptId>.`,
          );

        return;
      }

      case "osUpdate": {
        if (scope === "user")
          return yield* Effect.fail(
            `"${kind}" is a device-wide operating system rule and cannot be user-scoped.`,
          );

        const parsed = parseOsUpdateConfiguration(data);

        if (!parsed.ok)
          return yield* Effect.fail(
            `"${kind}" must contain minimumVersion (null or a dotted version), enforcement ("off", "warn" or "enforce") and deferralDays (0-365). Enforcement other than "off" requires a minimum.`,
          );

        return;
      }

      case "lockScreenMessage": {
        if (scope === "user")
          return yield* Effect.fail(
            `"${kind}" is delivered to the device and cannot be user-scoped.`,
          );
        const record = asRecord(data);

        if (
          record?.includeAssetTag !== undefined &&
          !Schema.is(Schema.Boolean)(record.includeAssetTag)
        )
          return yield* Effect.fail(`"${kind}.includeAssetTag" must be a boolean.`);

        const parsed = parseAppleLockScreenMessageConfiguration(data);

        if (!parsed)
          return yield* Effect.fail(
            `"${kind}" requires a non-empty "message". Optionally set "includeAssetTag" to a boolean.`,
          );

        if (parsed.message.length > APPLE_LOCK_SCREEN_MESSAGE_MAX_LENGTH)
          return yield* Effect.fail(
            `"${kind}.message" must be at most ${APPLE_LOCK_SCREEN_MESSAGE_MAX_LENGTH} characters.`,
          );

        if (!normalizeAppleLockScreenMessage(parsed.message))
          return yield* Effect.fail(`"${kind}.message" cannot be empty.`);

        return;
      }

      case "custom": {
        const record = asRecord(data);

        if (!record || !Schema.is(Schema.String)(record.content) || record.content.length === 0)
          return yield* Effect.fail(`"${kind}" requires a base64 encoded "content" string`);
        let bytes: Uint8Array;

        try {
          bytes = decodeBase64(record.content);
        } catch {
          return yield* Effect.fail(`"${kind}.content" is not valid base64`);
        }

        const text = new TextDecoder().decode(bytes);
        const parsed = yield* Effect.exit(parsePlist(text));
        const inspection = yield* Effect.promise(() => inspectMobileconfig(bytes));

        if (inspection) {
          const escrowProblem = yield* Effect.promise(() =>
            validateEscrowConfiguration(inspection, {
              certificateFingerprintSha256: context.escrowCertificateFingerprintSha256,
            }),
          );

          if (escrowProblem) return yield* Effect.fail(`"${kind}": ${escrowProblem}`);
        }

        if (Exit.isFailure(parsed)) {
          // A CMS/PKCS#7-wrapped profile keeps its code signature and is
          // deployed verbatim. We only check that it carries an embedded
          // plist; the device is responsible for validating the signer.
          if (isSignedMobileconfig(bytes, text)) {
            if (scope === "user")
              return yield* Effect.fail(
                `"${kind}" is user-scoped, but a signed mobileconfig cannot be inspected for PayloadScope "User". Use an unsigned profile or a declaration.`,
              );

            return;
          }

          const cause = parsed.cause;

          return yield* Effect.fail(
            `"${kind}.content" is not a valid mobileconfig plist: ${String(cause)}`,
          );
        }

        const plist = parsed.value;

        if (!isPlistObject(plist))
          return yield* Effect.fail(`"${kind}.content" must contain a plist dictionary`);

        if (plist.PayloadType !== "Configuration")
          return yield* Effect.fail(
            `"${kind}.content" must have a top-level PayloadType of Configuration`,
          );

        if (
          !Schema.is(Schema.String)(plist.PayloadIdentifier) ||
          plist.PayloadIdentifier.length === 0
        )
          return yield* Effect.fail(`"${kind}.content" must have a PayloadIdentifier`);

        if (
          !Schema.is(Schema.String)(plist.PayloadDisplayName) ||
          plist.PayloadDisplayName.length === 0
        )
          return yield* Effect.fail(`"${kind}.content" must have a PayloadDisplayName`);

        const payloadScope = plistText(plist.PayloadScope);

        if (
          plist.PayloadScope !== undefined &&
          (payloadScope === undefined || !["System", "User"].includes(payloadScope))
        )
          return yield* Effect.fail(`"${kind}.content" PayloadScope must be System or User`);

        if (scope === "user" && payloadScope !== "User")
          return yield* Effect.fail(
            `"${kind}" is user-scoped, so its profile must declare PayloadScope "User" (Apple refuses to install a System profile in a user context).`,
          );

        if (scope === "device" && payloadScope === "User")
          return yield* Effect.fail(
            `"${kind}.content" declares PayloadScope "User"; mark the configuration as user scope so it is delivered on the user channel.`,
          );
        const payloads = payloadsFromMobileconfig(plist);

        if (payloads.length === 0)
          return yield* Effect.fail(
            `"${kind}.content" must contain at least one PayloadContent entry`,
          );
        const hasMdm = payloads.some((payload) => payload.PayloadType === "com.apple.mdm");

        if (hasMdm)
          return yield* Effect.fail(
            `"${kind}.content" contains a com.apple.mdm payload, which cannot be deployed as a managed profile`,
          );

        return;
      }

      case "android": {
        if (scope === "user")
          return yield* Effect.fail(
            `"${kind}" cannot be user-scoped: the Android Management API assigns a policy to a device, not a user.`,
          );
        const record = asRecord(data);

        if (!record) return yield* Effect.fail(`"${kind}" must be an object`);
        const policy = record.policy === undefined ? record : asRecord(record.policy);

        if (!policy) return yield* Effect.fail(`"${kind}.policy" must be an object`);

        if ("name" in policy || "policyName" in policy)
          return yield* Effect.fail(`"${kind}.policy" must not contain name or policyName`);

        return;
      }

      case "windows": {
        const record = asRecord(data);

        if (!record) return yield* Effect.fail(`"${kind}" must be an object`);
        const nodes = Schema.is(JsonArray)(record.nodes) ? record.nodes : [record];

        if (nodes.length === 0)
          return yield* Effect.fail(`"${kind}" must contain at least one OMA-URI node`);

        for (const node of nodes) {
          if (!isJsonObject(node))
            return yield* Effect.fail(`Every "${kind}" node must be an object`);

          if (!Schema.is(Schema.String)(node.omaUri) || !node.omaUri.startsWith("./"))
            return yield* Effect.fail(
              `"${kind}.omaUri" must be a Windows OMA-URI starting with "./"`,
            );

          const perUserUri = node.omaUri.startsWith("./User/");

          if (scope === "user" && !perUserUri)
            return yield* Effect.fail(
              `"${kind}.omaUri" must start with "./User/" for user scope; "${node.omaUri}" is device-scoped.`,
            );

          if (scope === "device" && perUserUri)
            return yield* Effect.fail(
              `"${kind}.omaUri" is a per-user setting ("${node.omaUri}"). Mark the configuration as user scope, or use a device-scoped CSP.`,
            );

          if (node.value === undefined || node.value === null)
            return yield* Effect.fail(`"${kind}.value" is required`);

          if (
            node.format !== undefined &&
            !(
              Schema.is(Schema.String)(node.format) &&
              ["int", "chr", "bool", "xml", "b64", "node"].includes(node.format)
            )
          )
            return yield* Effect.fail(`"${kind}.format" must be int, chr, bool, xml, b64 or node`);
        }

        return;
      }

      case "windows-laps": {
        if (scope === "user")
          return yield* Effect.fail(
            `"${kind}" is device-scoped: the Windows LAPS CSP manages a local account on the device.`,
          );

        const policy = parseWindowsLapsPolicy(data);

        if (!policy)
          return yield* Effect.fail(
            `"${kind}" must be an object with a backupDirectory of "entra-id", "active-directory" or "disabled".`,
          );

        const problem = windowsLapsPolicyProblem(policy);

        if (problem) return yield* Effect.fail(problem);

        return;
      }

      case "certificate":
      case "windowsCertificate":
      case "androidCertificate": {
        if (scope === "user")
          return yield* Effect.fail(
            `"${kind}" installs a trusted root as a device credential asset; user-channel certificate assets are not implemented.`,
          );
        const record = asRecord(data);

        if (!record) return yield* Effect.fail(`"${kind}" must be an object`);
        const problem = pemProblem(kind, record);

        if (problem) return yield* Effect.fail(problem);

        const parsedCertificate = yield* Effect.exit(describeScepCa(record.pem as string));

        if (Exit.isFailure(parsedCertificate))
          return yield* Effect.fail(`"${kind}.pem" is not a parseable X.509 certificate`);

        return;
      }

      case "pkcs":
      case "pfx": {
        const support = certificateKindPlatformSupport(kind);

        if (!support.supported)
          return yield* Effect.fail(`"${kind}": ${support.reason ?? "Unsupported platform"}`);

        const record = asRecord(data);

        if (!record) return yield* Effect.fail(`"${kind}" must be an object`);

        if ("pfx" in record || "password" in record)
          return yield* Effect.fail(
            `"${kind}" carries secret certificate material. Upload it through the policy editor so it can be sealed; secrets cannot be stored in policy JSON.`,
          );

        // Android client certificates are rejected above. Apple supports both
        // channels; Windows needs the CSP's User path, which the stored channel
        // records so delivery never has to guess.
        if (parsed.platform === "windows") {
          const channelProblem = certificateChannelProblem(kind, record, scope);

          if (channelProblem) return yield* Effect.fail(channelProblem);
        }

        if (parsed.platform === "apple" && scope === "user" && parsed.type === "pfx") {
          // DDM identity assets are user-scoped; legacy profiles are not.
          // Accept the configuration so an upgraded device can use it, and let
          // legacy delivery report it as unsupported.
        }

        const schema =
          parsed.type === "pkcs" ? PkcsCertificateConfiguration : PfxCertificateConfiguration;

        if (!Schema.is(schema)(record))
          return yield* Effect.fail(
            parsed.type === "pkcs"
              ? `"${kind}" needs certificate metadata plus ca, template, subjectNameFormat and keyUsage. Upload the issued PKCS#12 with its leaf certificate the first time you save.`
              : `"${kind}" needs certificate metadata. Upload the PKCS#12 with its leaf certificate the first time you save.`,
          );

        if (parsed.type === "pkcs") {
          const configuration = record as typeof PkcsCertificateConfiguration.Type;

          if (!configuration.template.trim())
            return yield* Effect.fail(`"${kind}.template" is required`);

          if (!configuration.subjectNameFormat.trim())
            return yield* Effect.fail(`"${kind}.subjectNameFormat" is required`);

          if (!configuration.keyUsage.trim())
            return yield* Effect.fail(`"${kind}.keyUsage" is required`);

          if (
            configuration.validityDays !== undefined &&
            (!Number.isFinite(configuration.validityDays) ||
              configuration.validityDays < 1 ||
              configuration.validityDays > 3650)
          )
            return yield* Effect.fail(`"${kind}.validityDays" must be between 1 and 3650`);

          if (
            configuration.renewalThresholdPercent !== undefined &&
            (!Number.isFinite(configuration.renewalThresholdPercent) ||
              configuration.renewalThresholdPercent < 1 ||
              configuration.renewalThresholdPercent > 90)
          )
            return yield* Effect.fail(`"${kind}.renewalThresholdPercent" must be between 1 and 90`);
        }

        return;
      }

      case "appleMail": {
        const record = asRecord(data);

        if (!record) return yield* Effect.fail(`"${kind}" must be an object`);

        if (!Schema.is(AppleMailConfiguration)(record))
          return yield* Effect.fail(
            `"${kind}" needs incoming and outgoing mail server settings (hostName and authenticationMethod) and optional S/MIME settings`,
          );

        const configuration = record as typeof AppleMailConfiguration.Type;

        for (const server of [configuration.incoming, configuration.outgoing]) {
          if (Schema.is(Schema.JsonObject)(server) && "password" in server)
            return yield* Effect.fail(
              `"${kind}" must not contain mail server passwords. Policy JSON is returned by the API and copied into snapshots and exports; use SSO/None, a custom mobileconfig, or an identity-based setup.`,
            );
        }

        const siblings = new Set(context.configurationKinds ?? []);
        const checkReference = (
          direction: "signing" | "encryption",
          certificateKind: string | undefined,
        ): string | null => {
          if (!certificateKind) return null;

          const certificate = parseConfigurationKind(certificateKind);

          if (
            !isAppleCertificateKind(certificateKind) ||
            !isIdentityCertificateKind(certificateKind)
          )
            return `"${kind}.smime.${direction}.certificateKind" must reference an Apple PKCS or PFX identity in this policy`;

          if (siblings.size > 0 && !siblings.has(certificateKind))
            return `"${kind}.smime.${direction}.certificateKind" references "${certificateKind}", which is not part of this policy`;

          const certificateScope = context.configurationScopes?.[certificateKind];

          if (certificateScope !== undefined && certificateScope !== scope)
            return `"${kind}.smime.${direction}.certificateKind" references a ${certificateScope}-scoped identity; S/MIME and its identity must use the same delivery channel`;

          if (certificate.type === "certificate")
            return `"${kind}.smime.${direction}.certificateKind" must be an identity (PKCS or PFX), not a trusted root`;

          return null;
        };

        for (const [direction, value] of [
          ["signing", configuration.smime?.signing],
          ["encryption", configuration.smime?.encryption],
        ] as const) {
          if (!value?.enabled) continue;
          const problem = checkReference(direction, value.certificateKind);

          if (problem) return yield* Effect.fail(problem);
        }

        return;
      }

      case "declaration": {
        const record = asRecord(data);

        if (!record || !Schema.is(Schema.String)(record.kind) || record.kind.length === 0)
          return yield* Effect.fail(`"${kind}" requires a declaration "kind" string`);

        if (!record.kind.startsWith("com.apple."))
          return yield* Effect.fail(
            `"${kind}.kind" must be an Apple declaration type (for example com.apple.configuration.services.configuration-files)`,
          );

        if (!isJsonObject(record.configuration))
          return yield* Effect.fail(`"${kind}" requires a "configuration" object`);

        if (scope === "user" && !USER_SCOPED_DECLARATIONS.has(record.kind))
          return yield* Effect.fail(
            `"${record.kind}" has no user scope on macOS according to Apple's declaration schema.`,
          );

        return;
      }
    }
  });

const declarationTypeFor = (row: PolicyConfigurationRow): string | null => {
  const parsed = parseConfigurationKind(row.kind);

  switch (parsed.type) {
    case "device":
    case "custom":
      return "com.apple.configuration.legacy";
    case "appProtection":
      return appleAppProtectionPayload(row.data) ? "com.apple.configuration.legacy" : null;
    case "certificate":
      return "com.apple.configuration.security.certificate";
    case "pkcs":
    case "pfx":
      return parsed.platform === "apple" ? "com.apple.configuration.security.identity" : null;
    case "appleMail":
      return "com.apple.configuration.account.mail";
    case "windowsCertificate":
    case "androidCertificate":
    case "windows":
    case "windows-laps":
    case "windowsUpdate":
    case "android":
      return null;
    case "declaration": {
      const data = asRecord(row.data);
      const kind = data?.kind;

      return Schema.is(Schema.String)(kind) ? kind : null;
    }
    case "osUpdate":
      return APPLE_SOFTWARE_UPDATE_ENFORCEMENT_TYPE;

    default:
      return null;
  }
};

/**
 * Server tokens incorporate the actual payload plus anything that appears in
 * the rendered declaration (for legacy profiles that means origin and device
 * token). A content edit therefore always produces a new token.
 */
/**
 * Content hash used for declaration server tokens.
 *
 * Must match the hash written when a policy is saved (`jsonHash`), so a
 * configuration whose variables resolved to the stored text keeps its token.
 */
export const configurationServerToken = async (
  row: PolicyConfigurationRow,
  context: Pick<DeclarationContext, "origin" | "deviceToken">,
): Promise<string> => {
  // The OS-update payload carries its own savedAtMs anchor, so the content
  // hash already changes when a rule is re-saved. The token is therefore the
  // stored hash, which is also what declaration reports are compared with.
  if (isLegacyKind(row.kind)) {
    return (
      await sha256Hex(
        [row.hash, context.origin, context.deviceToken, row.policyId, row.kind].join("\u0000"),
      )
    ).toUpperCase();
  }

  return row.hash;
};

/**
 * Asset declaration server token.
 *
 * It rotates on the same fixed window as the signed `DataURL`, so a device
 * whose declaration is still cached is told to fetch the new declaration before
 * its previous link expires. The window is part of the token, not the exact
 * issuance time, so every device in a tenant converges on the same value.
 */
export const configurationAssetServerToken = async (
  row: PolicyConfigurationRow,
  context: Pick<DeclarationContext, "origin" | "deviceToken" | "now">,
): Promise<string> =>
  (
    await sha256Hex(
      [
        row.hash,
        context.origin,
        context.deviceToken,
        row.policyId,
        row.kind,
        String(appleAssetTokenEpoch(context.now)),
      ].join("\u0000"),
    )
  ).toUpperCase();

export const configurationProfileUrl = async (
  row: PolicyConfigurationRow,
  context: DeclarationContext,
): Promise<string> => {
  const expiresAt = appleAssetTokenExpiresAt(context.now);

  const token = await signAppleProfileToken(context.authSecret, {
    policyId: row.policyId,
    kind: row.kind,
    deviceToken: context.deviceToken,
    deviceId: context.deviceId,
    expiresAt,
  });

  const origin = trimTrailingSlash(context.origin);

  return `${origin}/mdm/apple/profiles/${encodeURIComponent(context.deviceToken)}/${encodeURIComponent(row.policyId)}/${encodeURIComponent(row.kind)}?token=${encodeURIComponent(token)}&deviceId=${encodeURIComponent(context.deviceId)}&expiresAt=${expiresAt}`;
};

const mailServerDeclaration = (server: {
  readonly hostName: string;
  readonly port?: number;
  readonly authenticationMethod: string;
}) => ({
  HostName: server.hostName,
  ...(server.port !== undefined ? { Port: server.port } : {}),
  AuthenticationMethod: server.authenticationMethod,
});

/**
 * Apple's DDM mail declaration.
 *
 * Password and other credential-based authentication needs a separate
 * `com.apple.asset.credential.userpassword` asset, which Mattrax does not
 * create; `policySupport` reports that combination as unsupported on DDM
 * instead of sending a declaration Apple will reject. `None` (for example
 * Kerberos/SSO) is valid without one.
 */
export const appleMailDeclarationPayload = (
  row: PolicyConfigurationRow,
  configuration: typeof AppleMailConfiguration.Type,
  options: { readonly smime?: boolean } = {},
) => {
  const referenceFor = (certificateKind: string | undefined) =>
    certificateKind ? configurationAssetIdentifier(row.policyId, certificateKind) : undefined;
  // Apple only defines account.mail S/MIME for iOS 17+; macOS rejects the key.
  const signing = options.smime === false ? undefined : configuration.smime?.signing;
  const encryption = options.smime === false ? undefined : configuration.smime?.encryption;
  const smime = {
    ...(signing
      ? {
          Signing: {
            Enabled: signing.enabled,
            ...(signing.certificateKind
              ? { IdentityAssetReference: referenceFor(signing.certificateKind) }
              : {}),
            ...(signing.userOverrideable !== undefined
              ? { UserOverrideable: signing.userOverrideable }
              : {}),
            ...(signing.identityUserOverrideable !== undefined
              ? { IdentityUserOverrideable: signing.identityUserOverrideable }
              : {}),
          },
        }
      : {}),
    ...(encryption
      ? {
          Encryption: {
            Enabled: encryption.encryptByDefault ?? encryption.enabled,
            ...(encryption.certificateKind
              ? { IdentityAssetReference: referenceFor(encryption.certificateKind) }
              : {}),
            ...(encryption.userOverrideable !== undefined
              ? { UserOverrideable: encryption.userOverrideable }
              : {}),
            ...(encryption.identityUserOverrideable !== undefined
              ? { IdentityUserOverrideable: encryption.identityUserOverrideable }
              : {}),
            ...(encryption.perMessageSwitchEnabled !== undefined
              ? { PerMessageSwitchEnabled: encryption.perMessageSwitchEnabled }
              : {}),
          },
        }
      : {}),
  };

  return {
    ...(configuration.visibleName ? { VisibleName: configuration.visibleName } : {}),
    IncomingServer: {
      ServerType: configuration.incoming.serverType,
      ...mailServerDeclaration(configuration.incoming),
    },
    OutgoingServer: mailServerDeclaration(configuration.outgoing),
    ...(Object.keys(smime).length > 0 ? { SMIME: smime } : {}),
  };
};

export const buildConfigurationDeclaration = async (
  row: PolicyConfigurationRow,
  context: DeclarationContext,
): Promise<CompiledDeclaration | null> => {
  const type = declarationTypeFor(row);

  if (!type) return null;

  const identifier = configurationDeclarationIdentifier(row.policyId, row.kind);
  const serverToken = await configurationServerToken(row, context);

  switch (parseConfigurationKind(row.kind).type) {
    case "device":
    case "custom":
    case "appProtection":
      return {
        Type: type,
        Identifier: identifier,
        ServerToken: serverToken,
        Payload: { ProfileURL: await configurationProfileUrl(row, context) },
      };
    case "certificate":
    case "pkcs":
    case "pfx":
      return {
        Type: type,
        Identifier: identifier,
        ServerToken: serverToken,
        Payload: {
          CredentialAssetReference: configurationAssetIdentifier(row.policyId, row.kind),
        },
      };
    case "appleMail": {
      const data = asRecord(row.data);
      const configuration = data
        ? Option.getOrUndefined(Schema.decodeUnknownOption(AppleMailConfiguration)(data))
        : undefined;

      if (!configuration) return null;

      return {
        Type: type,
        Identifier: identifier,
        ServerToken: serverToken,
        Payload: appleMailDeclarationPayload(row, configuration, {
          smime: context.osFamily === undefined ? true : context.osFamily === "iOS",
        }),
      };
    }
    case "declaration": {
      const data = asRecord(row.data);
      const payload = data?.configuration;

      return {
        Type: type,
        Identifier: identifier,
        ServerToken: serverToken,
        Payload: isJsonObject(payload) ? payload : {},
      };
    }
    case "osUpdate": {
      const rule = osPolicyRuleFromConfiguration({
        kind: row.kind,
        data: row.data,
        updatedAt: row.updatedAt ?? new Date(0),
      });

      // Only an enforcing Apple rule produces a declaration. A warn/off rule
      // still exists so compliance and the policy page describe it, but it
      // changes no device.
      const declaration = appleSoftwareUpdateEnforcementDeclaration(rule);

      if (!declaration) return null;

      return {
        Type: type,
        Identifier: identifier,
        ServerToken: serverToken,
        Payload: declaration.Payload,
      };
    }

    default:
      return null;
  }
};

export const buildAssetDeclaration = async (
  row: PolicyConfigurationRow,
  context: DeclarationContext,
): Promise<CompiledDeclaration | null> => {
  const parsed = parseConfigurationKind(row.kind);

  if (!isAppleCertificateKind(row.kind)) return null;
  const data = asRecord(row.data);

  const identifier = configurationAssetIdentifier(row.policyId, row.kind);
  const serverToken = await configurationAssetServerToken(row, context);

  const assetToken = await signAppleAssetToken(context.authSecret, {
    policyId: row.policyId,
    kind: row.kind,
    deviceId: context.deviceId,
    expiresAt: appleAssetTokenExpiresAt(context.now),
  });

  const origin = trimTrailingSlash(context.origin);
  const dataUrl = `${origin}/mdm/apple/assets/${encodeURIComponent(identifier)}?token=${encodeURIComponent(assetToken)}`;

  if (parsed.type !== "certificate") {
    // A DDM identity is a JSON credential document (Password + base64 PKCS#12)
    // served by the same signed asset endpoint. Its hash and size are computed
    // when the asset is fetched, so they are omitted here rather than guessed.
    return {
      Type: "com.apple.asset.credential.identity",
      Identifier: identifier,
      ServerToken: serverToken,
      Payload: {
        Reference: {
          DataURL: dataUrl,
          ContentType: "application/json",
        },
      },
    };
  }

  if (!Schema.is(Schema.String)(data?.pem)) return null;

  const pemBytes = encoder.encode(data.pem);

  return {
    Type: "com.apple.asset.credential.certificate",
    Identifier: identifier,
    ServerToken: serverToken,
    Payload: {
      Reference: {
        DataURL: dataUrl,
        ContentType: "application/pem",
        "Hash-SHA-256": bytesToBase64(
          new Uint8Array(await crypto.subtle.digest("SHA-256", pemBytes)),
        ),
        Size: pemBytes.byteLength,
      },
    },
  };
};

const stableUuid = async (value: string): Promise<string> => {
  const digest = new Uint8Array(
    await crypto.subtle.digest("SHA-256", new TextEncoder().encode(value)),
  ).slice(0, 16);

  digest[6] = (digest[6] & 0x0f) | 0x50;
  digest[8] = (digest[8] & 0x3f) | 0x80;
  const hex = Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("");

  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
};

/** Reverse-DNS prefix of the per-device lock screen profile. */
export const APPLE_LOCK_SCREEN_PROFILE_IDENTIFIER_PREFIX = "app.mattrax.lockscreen.";

export const appleLockScreenProfileIdentifier = (deviceId: string) =>
  `${APPLE_LOCK_SCREEN_PROFILE_IDENTIFIER_PREFIX}${deviceId}`;

/**
 * Build the supervised iOS/iPadOS lock screen profile.
 *
 * Apple publishes the feature as the `com.apple.shareddeviceconfiguration`
 * profile payload, not as an MDM command. `LockScreenFootnote` is the current
 * message key (`IfLostReturnToMessage` is deprecated) and
 * `AssetTagInformation` is the asset tag.
 */
export const buildAppleLockScreenProfile = async (input: {
  readonly deviceId: string;
  readonly message: string;
  readonly assetTagInfo?: string | null;
}): Promise<{
  readonly identifier: string;
  readonly policyId: string;
  readonly kind: string;
  readonly content: Uint8Array;
}> => {
  const identifier = appleLockScreenProfileIdentifier(input.deviceId);
  const assetTagInfo = input.assetTagInfo?.trim();
  const payload = {
    ...(assetTagInfo ? { AssetTagInformation: assetTagInfo } : {}),
    LockScreenFootnote: input.message,
    PayloadDisplayName: "Lock screen message",
    PayloadIdentifier: `${identifier}.payload`,
    PayloadType: "com.apple.shareddeviceconfiguration",
    PayloadUUID: await stableUuid(`mattrax:${identifier}:payload`),
    PayloadVersion: 1,
  };
  const plist = await Effect.runPromise(
    serializePlist({
      PayloadContent: [payload],
      PayloadDisplayName: "Mattrax lock screen message",
      PayloadIdentifier: identifier,
      PayloadOrganization: "Mattrax",
      PayloadType: "Configuration",
      PayloadUUID: await stableUuid(`mattrax:${identifier}`),
      PayloadVersion: 1,
    }),
  );

  return {
    identifier,
    policyId: "lock-screen",
    kind: APPLE_LOCK_SCREEN_MESSAGE_CONFIGURATION_KIND,
    content: encoder.encode(plist),
  };
};

/** The values a built lock screen profile carries, read back for acknowledgement. */
export type AppleLockScreenProfileContent = {
  readonly identifier: string;
  readonly message: string;
  readonly assetTagInfo: string | null;
};

/** Decode a lock screen profile and return the message it sends. */
export const readAppleLockScreenProfile = async (
  content: Uint8Array,
): Promise<AppleLockScreenProfileContent | undefined> => {
  const inspection = await inspectMobileconfig(content);

  if (!inspection?.identifier) return undefined;
  const payload = payloadsFromMobileconfig(inspection.plist).find(
    (candidate) => plistText(candidate.PayloadType) === "com.apple.shareddeviceconfiguration",
  );

  if (!payload) return undefined;
  const message = plistText(payload.LockScreenFootnote);

  if (!message) return undefined;

  return {
    identifier: inspection.identifier,
    message,
    assetTagInfo: plistText(payload.AssetTagInformation) ?? null,
  };
};
const legacyDeviceProfile = async (row: PolicyConfigurationRow) => {
  const data = asRecord(row.data);
  const allowCamera = data?.camera !== false;
  const uuid = await stableUuid(`mattrax:${row.policyId}:${row.kind}`);

  return {
    PayloadContent: [
      {
        allowCamera,
        PayloadIdentifier: `app.mattrax.p.${row.policyId}.${row.kind}.applicationaccess`,
        PayloadType: "com.apple.applicationaccess",
        PayloadUUID: await stableUuid(`mattrax:${row.policyId}:${row.kind}:payload`),
        PayloadVersion: 1,
      },
    ],
    PayloadDisplayName: `Mattrax policy ${row.policyId}`,
    PayloadIdentifier: `app.mattrax.p.${row.policyId}.${row.kind}`,
    PayloadOrganization: "Mattrax",
    PayloadType: "Configuration",
    PayloadUUID: uuid,
    PayloadVersion: 1,
  };
};

/**
 * Render the legacy `.mobileconfig` for a policy configuration.
 * Returns null for kinds that are not served as legacy profiles.
 */
/** Apple's legacy mail payload uses a different authentication enum. */
const legacyMailAuthentication = (value: string): string => {
  switch (value) {
    case "Password":
      return "EmailAuthPassword";
    case "CRAMMD5":
      return "EmailAuthCRAMMD5";
    case "NTLM":
      return "EmailAuthNTLM";
    case "HTTPMD5":
      return "EmailAuthHTTPMD5";
    default:
      return "EmailAuthNone";
  }
};

/**
 * Render the legacy `.mobileconfig` for a policy configuration.
 * Returns null for kinds that are not served as legacy profiles.
 */
export const buildLegacyProfile = async (
  row: PolicyConfigurationRow,
  options: {
    readonly material?: PolicyCertificateMaterial | null;
    /** Material for a certificate kind referenced by an Apple mail profile. */
    readonly materialFor?: (kind: string) => PolicyCertificateMaterial | null | undefined;
    /** Apple family; S/MIME mail keys are iOS-only. */
    readonly osFamily?: string | null;
  } = {},
): Promise<{ content: Uint8Array; contentType: string } | null> => {
  const parsed = parseConfigurationKind(row.kind);

  if (parsed.type === "custom") {
    const content = asRecord(row.data)?.content;

    if (!Schema.is(Schema.String)(content)) return null;

    return {
      content: decodeBase64(content),
      contentType: "application/x-apple-aspen-config",
    };
  }

  if (parsed.type === "device") {
    const plist = await Effect.runPromise(serializePlist(await legacyDeviceProfile(row)));

    return {
      content: encoder.encode(plist),
      contentType: "application/x-apple-aspen-config",
    };
  }

  if (parsed.type === "appProtection") {
    const payload = appleAppProtectionPayload(row.data);

    // Android-only settings (a work profile lock, for example) must not become
    // an empty Apple profile the device would install for no reason.
    if (!payload) return null;

    const plist = await Effect.runPromise(
      serializePlist({
        PayloadContent: [
          {
            ...payload,
            PayloadDisplayName: "Mattrax app protection",
            PayloadIdentifier: `app.mattrax.p.${row.policyId}.${row.kind}.applicationaccess`,
            PayloadType: "com.apple.applicationaccess",
            PayloadUUID: await stableUuid(`mattrax:${row.policyId}:${row.kind}:payload`),
            PayloadVersion: 1,
          },
        ],
        PayloadDisplayName: `Mattrax app protection ${row.policyId}`,
        PayloadIdentifier: `app.mattrax.p.${row.policyId}.${row.kind}.legacy`,
        PayloadOrganization: "Mattrax",
        PayloadType: "Configuration",
        PayloadUUID: await stableUuid(`mattrax:${row.policyId}:${row.kind}:legacy`),
        PayloadVersion: 1,
      }),
    );

    return {
      content: encoder.encode(plist),
      contentType: "application/x-apple-aspen-config",
    };
  }

  // Certificates are an asset in DDM. The legacy equivalent Apple installs from
  // a profile is a `com.apple.security.pkcs1` payload, which is what a pre-DDM
  // device (or one below the certificate declaration's minimum OS) receives.
  if (parsed.type === "certificate") {
    const pem = asRecord(row.data)?.pem;

    if (!Schema.is(Schema.String)(pem)) return null;

    let der: Uint8Array;

    try {
      der = certificateDer(pem);
    } catch {
      return null;
    }

    const plist = await Effect.runPromise(
      serializePlist({
        PayloadContent: [
          {
            PayloadCertificateFileName: `${row.policyId}-${row.kind}.cer`,
            PayloadContent: der,
            PayloadDisplayName: `Mattrax certificate ${row.kind}`,
            PayloadIdentifier: `app.mattrax.p.${row.policyId}.${row.kind}.certificate`,
            PayloadType: "com.apple.security.pkcs1",
            PayloadUUID: await stableUuid(`mattrax:${row.policyId}:${row.kind}:certificate`),
            PayloadVersion: 1,
          },
        ],
        PayloadDisplayName: `Mattrax policy ${row.policyId}`,
        PayloadIdentifier: `app.mattrax.p.${row.policyId}.${row.kind}.legacy`,
        PayloadOrganization: "Mattrax",
        PayloadType: "Configuration",
        PayloadUUID: await stableUuid(`mattrax:${row.policyId}:${row.kind}:legacy`),
        PayloadVersion: 1,
      }),
    );

    return {
      content: encoder.encode(plist),
      contentType: "application/x-apple-aspen-config",
    };
  }

  // PKCS and imported PFX identities are a DDM identity asset on modern OSes.
  // A pre-DDM device receives the same PKCS#12 in a `com.apple.security.pkcs12`
  // payload, which is Apple's native profile representation.
  if (parsed.type === "pkcs" || parsed.type === "pfx") {
    const material = options.material;

    if (!material) return null;
    const data = asRecord(row.data);

    const plist = await Effect.runPromise(
      serializePlist({
        PayloadContent: [
          {
            PayloadCertificateFileName:
              data && Schema.is(Schema.String)(data.fileName)
                ? data.fileName
                : `${row.policyId}-${row.kind}.pfx`,
            PayloadContent: material.pfx,
            Password: material.password,
            PayloadDisplayName: `Mattrax identity ${row.kind}`,
            PayloadIdentifier: `app.mattrax.p.${row.policyId}.${row.kind}.identity`,
            PayloadType: "com.apple.security.pkcs12",
            PayloadUUID: await stableUuid(`mattrax:${row.policyId}:${row.kind}:identity`),
            PayloadVersion: 1,
          },
        ],
        PayloadDisplayName: `Mattrax identity ${row.kind}`,
        PayloadIdentifier: `app.mattrax.p.${row.policyId}.${row.kind}.legacy`,
        PayloadOrganization: "Mattrax",
        PayloadType: "Configuration",
        PayloadUUID: await stableUuid(`mattrax:${row.policyId}:${row.kind}:legacy`),
        PayloadVersion: 1,
      }),
    );

    return {
      content: encoder.encode(plist),
      contentType: "application/x-apple-aspen-config",
    };
  }

  if (parsed.type === "appleMail") {
    const data = asRecord(row.data);
    const configuration = data
      ? Option.getOrUndefined(Schema.decodeUnknownOption(AppleMailConfiguration)(data))
      : undefined;

    if (!configuration) return null;
    const content: Array<PlistObject> = [];

    const identityPayload = async (
      certificateKind: string | undefined,
    ): Promise<{ payload: PlistObject; uuid: string } | null> => {
      if (!certificateKind) return null;
      const material = options.materialFor?.(certificateKind);

      if (!material) return null;
      const uuid = await stableUuid(`mattrax:${row.policyId}:${certificateKind}:identity`);

      return {
        uuid,
        payload: {
          PayloadCertificateFileName: `${certificateKind}.pfx`,
          PayloadContent: material.pfx,
          Password: material.password,
          PayloadDisplayName: `Mattrax identity ${certificateKind}`,
          PayloadIdentifier: `app.mattrax.p.${row.policyId}.${certificateKind}.identity`,
          PayloadType: "com.apple.security.pkcs12",
          PayloadUUID: uuid,
          PayloadVersion: 1,
        },
      };
    };

    const smimeAllowed = options.osFamily !== "macOS";
    const signing = smimeAllowed
      ? await identityPayload(configuration.smime?.signing?.certificateKind)
      : null;
    const encryption = smimeAllowed
      ? await identityPayload(configuration.smime?.encryption?.certificateKind)
      : null;

    if (signing) content.push(signing.payload);
    if (encryption && encryption.uuid !== signing?.uuid) content.push(encryption.payload);

    const mailPayload: MutablePlistObject = {
      PayloadType: "com.apple.mail.managed",
      PayloadIdentifier: `app.mattrax.p.${row.policyId}.${row.kind}.mail`,
      PayloadUUID: await stableUuid(`mattrax:${row.policyId}:${row.kind}:mail`),
      PayloadVersion: 1,
      PayloadDisplayName: configuration.visibleName ?? "Mail account",
      EmailAccountName: configuration.visibleName ?? "Mail account",
      EmailAddress: configuration.emailAddress ?? "",
      EmailAccountType:
        configuration.incoming.serverType === "POP" ? "EmailTypePOP" : "EmailTypeIMAP",
      IncomingMailServerHostName: configuration.incoming.hostName,
      IncomingMailServerPortNumber: configuration.incoming.port ?? 993,
      IncomingMailServerUseSSL: true,
      IncomingMailServerAuthentication: legacyMailAuthentication(
        configuration.incoming.authenticationMethod,
      ),
      OutgoingMailServerHostName: configuration.outgoing.hostName,
      OutgoingMailServerPortNumber: configuration.outgoing.port ?? 587,
      OutgoingMailServerUseSSL: true,
      OutgoingMailServerAuthentication: legacyMailAuthentication(
        configuration.outgoing.authenticationMethod,
      ),
    };

    if (configuration.incoming.username)
      mailPayload.IncomingMailServerUsername = configuration.incoming.username;

    if (configuration.outgoing.username)
      mailPayload.OutgoingMailServerUsername = configuration.outgoing.username;

    if (smimeAllowed && configuration.smime?.signing) {
      mailPayload.SMIMESigningEnabled = configuration.smime.signing.enabled;

      if (signing) mailPayload.SMIMESigningCertificateUUID = signing.uuid;

      if (configuration.smime.signing.userOverrideable !== undefined)
        mailPayload.SMIMESigningUserOverrideable = configuration.smime.signing.userOverrideable;

      if (configuration.smime.signing.identityUserOverrideable !== undefined)
        mailPayload.SMIMESigningCertificateUUIDUserOverrideable =
          configuration.smime.signing.identityUserOverrideable;
    }

    if (smimeAllowed && configuration.smime?.encryption) {
      mailPayload.SMIMEEncryptionEnabled = configuration.smime.encryption.enabled;
      mailPayload.SMIMEEncryptByDefault =
        configuration.smime.encryption.encryptByDefault ?? configuration.smime.encryption.enabled;

      if (encryption) mailPayload.SMIMEEncryptionCertificateUUID = encryption.uuid;

      if (configuration.smime.encryption.userOverrideable !== undefined)
        mailPayload.SMIMEEncryptByDefaultUserOverrideable =
          configuration.smime.encryption.userOverrideable;

      if (configuration.smime.encryption.identityUserOverrideable !== undefined)
        mailPayload.SMIMEEncryptionCertificateUUIDUserOverrideable =
          configuration.smime.encryption.identityUserOverrideable;
    }

    content.push(mailPayload);

    const plist = await Effect.runPromise(
      serializePlist({
        PayloadContent: content,
        PayloadDisplayName: configuration.visibleName ?? "Mail account",
        PayloadIdentifier: `app.mattrax.p.${row.policyId}.${row.kind}.legacy`,
        PayloadOrganization: "Mattrax",
        PayloadType: "Configuration",
        PayloadUUID: await stableUuid(`mattrax:${row.policyId}:${row.kind}:legacy`),
        PayloadVersion: 1,
      }),
    );

    return {
      content: encoder.encode(plist),
      contentType: "application/x-apple-aspen-config",
    };
  }

  return null;
};

/**
 * Replace the FileVault escrow certificate in a configuration profile with the
 * tenant's certificate, so the CMS payload a Mac returns can be unwrapped.
 *
 * A profile the device already pinned to a foreign certificate is rejected by
 * `validateEscrowConfiguration` at save time; this is the delivery-time guard
 * for profiles saved before the tenant key existed and for signed profiles.
 */
export const applyEscrowCertificate = async (
  bytes: Uint8Array,
  certificatePem: string,
): Promise<{ content: Uint8Array } | { error: string }> => {
  const inspection = await inspectMobileconfig(bytes);

  if (!inspection) return { error: "The stored configuration profile could not be decoded." };

  if (!inspection.payloads.some((payload) => payload.type === ESCROW_PAYLOAD_TYPE))
    return { content: bytes };

  if (inspection.form !== "plist")
    return {
      error:
        "This signed configuration profile escrows FileVault keys and cannot be rewritten to use the tenant escrow certificate.",
    };

  const payloads = payloadsFromMobileconfig(inspection.plist).map((payload) => ({ ...payload }));
  const der = certificateDer(certificatePem);

  const escrowPayload = payloads.find(
    (payload) => plistText(payload.PayloadType) === ESCROW_PAYLOAD_TYPE,
  );

  if (!escrowPayload) return { content: bytes };

  const requestedUuid = plistText(escrowPayload.EncryptCertPayloadUUID);

  let certificatePayload = payloads.find(
    (payload) => plistText(payload.PayloadType) === ESCROW_CERTIFICATE_PAYLOAD_TYPE,
  );

  if (certificatePayload) {
    certificatePayload.PayloadContent = der;
  } else {
    certificatePayload = {
      PayloadCertificateFileName: "mattrax-filevault-escrow.cer",
      PayloadContent: der,
      PayloadDisplayName: "Mattrax FileVault escrow certificate",
      PayloadIdentifier: `${inspection.identifier ?? "app.mattrax"}.filevault-escrow`,
      PayloadType: ESCROW_CERTIFICATE_PAYLOAD_TYPE,
      PayloadUUID: requestedUuid ?? crypto.randomUUID().toUpperCase(),
      PayloadVersion: 1,
    };
    payloads.push(certificatePayload);
  }

  escrowPayload.EncryptCertPayloadUUID =
    plistText(certificatePayload.PayloadUUID) ?? requestedUuid ?? crypto.randomUUID().toUpperCase();

  const plist = await Effect.runPromise(
    serializePlist({ ...inspection.plist, PayloadContent: payloads }),
  );

  return { content: encoder.encode(plist) };
};

export const buildAssetContent = (
  row: PolicyConfigurationRow,
  options: { readonly material?: PolicyCertificateMaterial | null } = {},
): { content: Uint8Array; contentType: string } | null => {
  if (!isAppleCertificateKind(row.kind)) return null;

  const parsed = parseConfigurationKind(row.kind);

  if (parsed.type !== "certificate") {
    const material = options.material;

    if (!material) return null;

    // Apple's `com.apple.credential.identity` document. The device decrypts
    // the PKCS#12 with the password as it installs the identity.
    return {
      content: encoder.encode(
        JSON.stringify({
          Password: material.password,
          Identity: bytesToBase64(material.pfx),
        }),
      ),
      contentType: "application/json",
    };
  }

  const pem = asRecord(row.data)?.pem;

  if (!Schema.is(Schema.String)(pem)) return null;

  return { content: encoder.encode(pem), contentType: "application/pem" };
};

export const certificateOrganizationalUnit = (
  identityCertificate: string | undefined,
): string | null => {
  if (!identityCertificate) return null;
  let text = identityCertificate;

  try {
    text = decodeURIComponent(identityCertificate);
  } catch {
    // Header may already be decoded.
  }

  return text.match(/(?:^|[,/\n])\s*OU\s*=\s*([^,/\n]+)/i)?.[1]?.trim() ?? null;
};

/**
 * Assets are tenant-scoped. When the request carries the device's MDM identity
 * certificate (the normal mTLS path) the OU must match the policy owner. DDM
 * asset fetches use a signed URL instead and are validated separately.
 */
export const certificateAllowsOrganization = (
  identityCertificate: string | undefined,
  organizationId: string,
): boolean => certificateOrganizationalUnit(identityCertificate) === organizationId;

/**
 * Verify a DDM asset `DataURL` token.
 *
 * Returns the device token and expiry the link was issued for, or `null` when it
 * is malformed, expired, tampered with or belongs to another policy/kind. The
 * caller must resolve `deviceToken` and confirm the device is still enrolled for
 * the policy's tenant, which is what makes the link revocable.
 */
export const verifyAssetRequestToken = (
  authSecret: string,
  token: string | undefined,
  row: Pick<PolicyConfigurationRow, "policyId" | "kind">,
  now?: number,
): Promise<VerifiedAppleAssetToken | null> =>
  token
    ? verifyAppleAssetToken(authSecret, token, { policyId: row.policyId, kind: row.kind }, now)
    : Promise.resolve(null);
