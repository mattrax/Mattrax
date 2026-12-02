import { Effect, Option, Schema } from "effect";
import { openSecret, sealSecret } from "@mattrax/crypto";
import {
  AppleBusinessManagerError,
  describeAppleError,
  parseAbmTokenUpload,
} from "./appleBusinessManager.js";
import type { AbmTokenUpload } from "./appleBusinessManager.js";

/**
 * Apple School Manager credential shapes.
 *
 * ASM uses the same OAuth API account as ABM but with the `school.api` scope
 * for devices, MDM assignment and ADE. Users and classes are only exposed by
 * the separate Roster API, which uses an OAuth authorization-code grant and a
 * refresh token rather than a client assertion.
 *
 * Both credentials are sealed as JSON with `AUTH_SECRET`. The Roster client
 * secret and refresh token are bearer-grade secrets: they are never returned by
 * an API or written to an audit row.
 */

export type AsmApiCredential = {
  readonly kind: "asm_api";
  readonly clientId: string;
  readonly teamId: string;
  readonly keyId: string;
  readonly privateKeyPem: string;
  readonly scope: "school.api";
  readonly orgId?: string;
  readonly orgName?: string;
  readonly expiresAt: Date | null;
};

export type AsmRosterCredential = {
  readonly kind: "asm_roster";
  readonly clientId: string;
  readonly clientSecret: string;
  readonly refreshToken: string;
  readonly orgId?: string;
  readonly orgName?: string;
  /** Cached access token supplied by the upload, when present. */
  readonly accessToken?: string;
  readonly accessTokenExpiresAt?: Date | null;
};

export type AsmCredential = AsmApiCredential | AsmRosterCredential;

export type AsmApiTokenUpload = Omit<AbmTokenUpload, "scope">;

export type AsmRosterTokenUpload = {
  readonly content: string;
  readonly encoding?: "text" | "base64";
  readonly fileName?: string;
  readonly clientId?: string;
  readonly clientSecret?: string;
  readonly refreshToken?: string;
  readonly accessToken?: string;
  readonly expiresAt?: string;
  readonly orgId?: string;
  readonly orgName?: string;
};

type Mutable<T> = { -readonly [K in keyof T]: T[K] };

const fail = (kind: AppleBusinessManagerError["kind"], message: string, cause?: unknown) =>
  new AppleBusinessManagerError({ kind, message, cause });

const base64ToBytes = (value: string): Uint8Array => {
  const binary = atob(value.replaceAll(/\s/g, ""));

  return Uint8Array.from(binary, (char) => char.charCodeAt(0));
};

const decodeUploadText = (content: string, encoding: "text" | "base64" | undefined): string => {
  if (encoding !== "base64") return content;

  try {
    return new TextDecoder().decode(base64ToBytes(content));
  } catch (error) {
    throw fail("invalid_token", "The uploaded ASM credential is not valid base64.", error);
  }
};

/** A credential bundle read back from Apple or the sealed store. */
type CredentialRecord = { readonly [key: string]: Schema.Json | undefined };

const CredentialRecordSchema = Schema.Record(Schema.String, Schema.Json);

const uploadJson = (upload: AsmRosterTokenUpload): CredentialRecord | undefined => {
  const decoded = decodeUploadText(upload.content, upload.encoding).trim();

  if (!decoded) return undefined;

  try {
    return Option.getOrUndefined(
      Schema.decodeUnknownOption(CredentialRecordSchema)(JSON.parse(decoded)),
    );
  } catch {
    return undefined;
  }
};

const text = (value: Schema.Json | undefined): string | undefined =>
  Option.getOrUndefined(Schema.decodeUnknownOption(Schema.String)(value))?.trim() || undefined;

const parseExpiry = (value: Schema.Json | undefined): Date | null => {
  const raw = text(value);

  if (!raw) return null;

  const parsed = Date.parse(raw);

  return Number.isFinite(parsed) ? new Date(parsed) : null;
};

/**
 * Parse an ASM API account. The upload accepts the same shapes as ABM (JSON
 * bundle, PEM plus ids, base64) but always records the school API scope. A
 * legacy DEP `.p7m` token is refused: it cannot call the current API.
 */
export const parseAsmApiCredential = (
  upload: AsmApiTokenUpload,
): Effect.Effect<AsmApiCredential, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    const parsed = yield* parseAbmTokenUpload({ ...upload, scope: "school.api" });

    if (parsed.kind !== "abm_api")
      return yield* Effect.fail(
        fail(
          "invalid_token",
          "Apple School Manager needs an API account private key and its Client ID/Key ID. Legacy DEP server tokens cannot be used.",
        ),
      );

    return {
      ...parsed,
      kind: "asm_api" as const,
      scope: "school.api" as const,
    };
  });

/**
 * Parse the Roster API OAuth grant.
 *
 * Apple's consent flow returns an access token and a refresh token. Mattrax
 * stores the refresh token (plus the app's client id/secret) and mints a new
 * access token for each sync, so an expired one-hour token never fails a run.
 */
export const parseAsmRosterCredential = (
  upload: AsmRosterTokenUpload,
): Effect.Effect<AsmRosterCredential, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    const bundle = yield* Effect.try({
      try: () => uploadJson(upload),
      catch: (cause) =>
        cause instanceof AppleBusinessManagerError
          ? cause
          : fail("invalid_token", "The Roster API credential could not be read.", cause),
    });

    const clientId = text(bundle?.clientId) ?? upload.clientId?.trim();
    const clientSecret = text(bundle?.clientSecret) ?? upload.clientSecret?.trim();
    const refreshToken = text(bundle?.refreshToken) ?? upload.refreshToken?.trim();
    const orgId = text(bundle?.orgId) ?? upload.orgId?.trim();
    const orgName = text(bundle?.orgName) ?? upload.orgName?.trim();

    if (!clientId || !clientSecret || !refreshToken)
      return yield* Effect.fail(
        fail(
          "invalid_token",
          "The Roster API credential needs a Client ID, Client Secret and refresh token from Apple's OAuth consent flow.",
        ),
      );

    const credential: Mutable<AsmRosterCredential> = {
      kind: "asm_roster",
      clientId,
      clientSecret,
      refreshToken,
    };

    if (orgId) credential.orgId = orgId;
    if (orgName) credential.orgName = orgName;

    const accessToken = text(bundle?.accessToken) ?? upload.accessToken?.trim();

    if (accessToken) credential.accessToken = accessToken;

    const expiry = parseExpiry(bundle?.expiresAt ?? upload.expiresAt);

    if (expiry) credential.accessTokenExpiresAt = expiry;

    return credential;
  });

export const sealAsmCredential = async (
  authSecret: string,
  credential: AsmCredential,
): Promise<string> =>
  sealSecret(
    authSecret,
    JSON.stringify({
      ...credential,
      expiresAt: credential.kind === "asm_api" && credential.expiresAt
        ? credential.expiresAt.toISOString()
        : undefined,
      accessTokenExpiresAt:
        credential.kind === "asm_roster" && credential.accessTokenExpiresAt
          ? credential.accessTokenExpiresAt.toISOString()
          : undefined,
    }),
  );

const openAsmJson = (
  authSecret: string,
  sealed: string,
): Effect.Effect<CredentialRecord, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    const decoded = yield* Effect.tryPromise({
      try: () => openSecret(authSecret, sealed),
      catch: (cause) =>
        fail(
          "invalid_token",
          "The stored Apple School Manager credential could not be decrypted. Re-upload it.",
          cause,
        ),
    });

    const parsed = yield* Effect.try({
      try: () => JSON.parse(decoded) as Schema.Json,
      catch: (cause) =>
        fail(
          "invalid_token",
          "The stored Apple School Manager credential is malformed. Re-upload it.",
          cause,
        ),
    });

    const record = Option.getOrUndefined(Schema.decodeUnknownOption(CredentialRecordSchema)(parsed));

    if (!record)
      return yield* Effect.fail(
        fail("invalid_token", "The stored Apple School Manager credential is malformed."),
      );

    return record;
  });

export const openAsmApiCredential = (
  authSecret: string,
  sealed: string,
): Effect.Effect<AsmApiCredential, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    const value = yield* openAsmJson(authSecret, sealed);

    const clientId = text(value.clientId);
    const keyId = text(value.keyId);
    const privateKeyPem = text(value.privateKeyPem);

    if (!clientId || !keyId || !privateKeyPem)
      return yield* Effect.fail(
        fail("invalid_token", "The stored ASM API credential is incomplete. Re-upload it."),
      );

    const credential: Mutable<AsmApiCredential> = {
      kind: "asm_api",
      clientId,
      teamId: text(value.teamId) ?? clientId,
      keyId,
      privateKeyPem,
      scope: "school.api",
      expiresAt: parseExpiry(value.expiresAt),
    };

    const orgId = text(value.orgId);
    const orgName = text(value.orgName);

    if (orgId) credential.orgId = orgId;
    if (orgName) credential.orgName = orgName;

    if (credential.expiresAt && credential.expiresAt.getTime() <= Date.now())
      return yield* Effect.fail(
        fail("expired", "The Apple School Manager API credential has expired."),
      );

    return credential;
  });

export const openAsmRosterCredential = (
  authSecret: string,
  sealed: string,
): Effect.Effect<AsmRosterCredential, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    const value = yield* openAsmJson(authSecret, sealed);

    const clientId = text(value.clientId);
    const clientSecret = text(value.clientSecret);
    const refreshToken = text(value.refreshToken);

    if (!clientId || !clientSecret || !refreshToken)
      return yield* Effect.fail(
        fail("invalid_token", "The stored ASM Roster credential is incomplete. Re-upload it."),
      );

    const credential: Mutable<AsmRosterCredential> = {
      kind: "asm_roster",
      clientId,
      clientSecret,
      refreshToken,
    };

    const orgId = text(value.orgId);
    const orgName = text(value.orgName);
    const accessToken = text(value.accessToken);
    const accessTokenExpiresAt = parseExpiry(value.accessTokenExpiresAt);

    if (orgId) credential.orgId = orgId;
    if (orgName) credential.orgName = orgName;
    if (accessToken) credential.accessToken = accessToken;
    if (accessTokenExpiresAt) credential.accessTokenExpiresAt = accessTokenExpiresAt;

    return credential;
  });

/** Redacted one-line description of an Apple failure for status storage. */
export const describeAsmError = (cause: unknown): string =>
  describeAppleError(
    cause instanceof AppleBusinessManagerError ? cause.message : cause,
  );

/** Runtime guard for the settings JSON read from the database. */
export const AsmSharedIpadSettingsSchema = Schema.Struct({
  maximumUsers: Schema.NullOr(Schema.Number),
  temporarySessionOnly: Schema.Boolean,
  temporarySessionTimeoutSeconds: Schema.NullOr(Schema.Number),
  guestSessionAllowed: Schema.Boolean,
  allowIcloud: Schema.Boolean,
});
