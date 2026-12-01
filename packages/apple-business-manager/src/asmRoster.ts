import { Effect, Option, Schema } from "effect";
import {
  AppleBusinessManagerError,
  describeAppleError,
} from "./appleBusinessManager.js";
import type { AppleApiConfig } from "./appleBusinessManager.js";
import type { AsmRosterCredential } from "./asmCredential.js";

/**
 * Apple Roster API client and mapping.
 *
 * The Roster API is a separate Apple service from the Business/School Manager
 * API. It is the only programmatic source of ASM users and classes, and it is
 * authorized per app through Apple's OAuth consent flow (scopes for user and
 * class access). Apple syncs ASM from the school's SIS roughly daily, so a
 * roster run is expected to be a daily full listing rather than a delta.
 *
 * Every call uses an injected fetch and an explicit deadline; tests never
 * touch Apple.
 */

export const ASM_ROSTER_BASE_URL = "https://api-school.apple.com/rosterapi/v1";

export const ASM_ROSTER_TOKEN_URL = "https://appleid.apple.com/auth/oauth2/v2/token";

export const ASM_ROSTER_REQUEST_TIMEOUT_MS = 15_000;

export const ASM_ROSTER_PAGE_LIMIT = 200;

/** Guard a misbehaving endpoint that never clears its next page token. */
export const ASM_ROSTER_MAX_PAGES = 500;

export const ASM_ROSTER_MAX_ITEMS = 50_000;

const fail = (kind: AppleBusinessManagerError["kind"], message: string, cause?: unknown) =>
  new AppleBusinessManagerError({ kind, message, cause });

const asFailure = (cause: unknown, fallback: string) =>
  cause instanceof AppleBusinessManagerError
    ? cause
    : fail("upstream", `${fallback}: ${describeAppleError(cause)}`, cause);

const parseJson = (text: string): Schema.Json | undefined => {
  try {
    return Schema.decodeUnknownSync(Schema.Json)(JSON.parse(text));
  } catch {
    return undefined;
  }
};

const statusKind = (status: number): AppleBusinessManagerError["kind"] => {
  if (status === 401) return "unauthorized";
  if (status === 403) return "forbidden";
  if (status === 404) return "not_found";
  return "upstream";
};

/**
 * Exchange the stored refresh token for a short-lived Roster access token.
 * Apple returns a new token every hour; only the refresh token is persisted.
 */
export const refreshAsmRosterAccessToken = (
  credential: AsmRosterCredential,
  config: AppleApiConfig = {},
): Effect.Effect<
  { readonly accessToken: string; readonly expiresAt: Date },
  AppleBusinessManagerError
> =>
  Effect.gen(function* () {
    const doFetch = config.fetch ?? globalThis.fetch;
    const timeoutMs = config.timeoutMs ?? ASM_ROSTER_REQUEST_TIMEOUT_MS;
    const tokenUrl = config.rosterTokenUrl ?? ASM_ROSTER_TOKEN_URL;

    const body = new URLSearchParams({
      client_id: credential.clientId,
      client_secret: credential.clientSecret,
      grant_type: "refresh_token",
      refresh_token: credential.refreshToken,
    });

    const response = yield* Effect.tryPromise({
      try: () =>
        doFetch(tokenUrl, {
          method: "POST",
          headers: {
            accept: "application/json",
            "content-type": "application/x-www-form-urlencoded",
          },
          body,
          signal: AbortSignal.timeout(timeoutMs),
        }),
      catch: (cause) => asFailure(cause, "The Roster API token request failed"),
    }).pipe(
      Effect.timeoutOrElse({
        duration: timeoutMs,
        orElse: () =>
          Effect.fail(fail("upstream", `The Roster API token request timed out after ${timeoutMs}ms`)),
      }),
    );

    const text = yield* Effect.tryPromise({
      try: () => response.text(),
      catch: (cause) => asFailure(cause, "The Roster API token response could not be read"),
    });

    if (response.status < 200 || response.status > 299)
      return yield* Effect.fail(
        fail(
          response.status === 400 || response.status === 401 ? "unauthorized" : "upstream",
          `Apple rejected the Roster API grant (HTTP ${response.status}). Re-authorize the app in Apple School Manager and upload the new refresh token.`,
        ),
      );

    const json = parseJson(text);
    const decoded = Option.getOrUndefined(
      Schema.decodeUnknownOption(
        Schema.Struct({
          access_token: Schema.NonEmptyString,
          expires_in: Schema.optional(Schema.Number),
        }),
      )(json),
    );

    if (!decoded)
      return yield* Effect.fail(
        fail("invalid_response", "Apple's Roster API token response had no access token."),
      );

    const expiresIn = decoded.expires_in ?? 3600;

    return {
      accessToken: decoded.access_token,
      expiresAt: new Date((config.now?.() ?? Date.now()) + expiresIn * 1000),
    };
  });

const RosterUserSchema = Schema.Struct({
  id: Schema.NonEmptyString,
  givenName: Schema.optional(Schema.String),
  middleName: Schema.optional(Schema.String),
  familyName: Schema.optional(Schema.String),
  email: Schema.optional(Schema.String),
  grade: Schema.optional(Schema.String),
  roles: Schema.optional(Schema.Array(Schema.String)),
  roleLocationMapping: Schema.optional(
    Schema.Array(
      Schema.Struct({
        roleName: Schema.optional(Schema.String),
        locationId: Schema.optional(Schema.String),
      }),
    ),
  ),
  dateCreated: Schema.optional(Schema.String),
  dateLastModified: Schema.optional(Schema.String),
});

const RosterClassSchema = Schema.Struct({
  id: Schema.NonEmptyString,
  name: Schema.optional(Schema.String),
  displayName: Schema.optional(Schema.String),
  number: Schema.optional(Schema.String),
  room: Schema.optional(Schema.String),
  locationId: Schema.optional(Schema.String),
  instructorIds: Schema.optional(Schema.Array(Schema.String)),
  studentIds: Schema.optional(Schema.Array(Schema.String)),
  dateCreated: Schema.optional(Schema.String),
  dateLastModified: Schema.optional(Schema.String),
});

const RosterUsersPageSchema = Schema.Struct({
  users: Schema.Array(RosterUserSchema),
  nextPageToken: Schema.optional(Schema.String),
  moreToFollow: Schema.optional(Schema.Boolean),
});

const RosterClassesPageSchema = Schema.Struct({
  classes: Schema.Array(RosterClassSchema),
  nextPageToken: Schema.optional(Schema.String),
  moreToFollow: Schema.optional(Schema.Boolean),
});

export type AsmRosterUser = typeof RosterUserSchema.Type;
export type AsmRosterClass = typeof RosterClassSchema.Type;

export type AsmRosterSnapshot = {
  readonly users: ReadonlyArray<AsmRosterUser>;
  readonly classes: ReadonlyArray<AsmRosterClass>;
};

export type AsmRosterOrganization = {
  readonly id: string;
  readonly name?: string;
  readonly type?: string;
};

const rosterRequest = <T>(
  schema: Schema.Decoder<T>,
  url: string,
  accessToken: string,
  timeoutMs: number,
  doFetch: typeof globalThis.fetch,
): Effect.Effect<T, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    const response = yield* Effect.tryPromise({
      try: () =>
        doFetch(url, {
          headers: {
            accept: "application/json",
            authorization: `Bearer ${accessToken}`,
          },
          signal: AbortSignal.timeout(timeoutMs),
        }),
      catch: (cause) => asFailure(cause, "The Roster API request failed"),
    }).pipe(
      Effect.timeoutOrElse({
        duration: timeoutMs,
        orElse: () =>
          Effect.fail(fail("upstream", `The Roster API request timed out after ${timeoutMs}ms`)),
      }),
    );

    const text = yield* Effect.tryPromise({
      try: () => response.text(),
      catch: (cause) => asFailure(cause, "The Roster API response could not be read"),
    });

    if (response.status < 200 || response.status > 299)
      return yield* Effect.fail(
        fail(statusKind(response.status), `The Roster API returned HTTP ${response.status}.`),
      );

    const json = parseJson(text);

    if (json === undefined)
      return yield* Effect.fail(
        fail("invalid_response", "The Roster API returned invalid JSON."),
      );

    const decoded = Option.getOrUndefined(Schema.decodeUnknownOption(schema)(json));

    if (decoded === undefined)
      return yield* Effect.fail(
        fail("invalid_response", "The Roster API returned an invalid response shape."),
      );

    return decoded;
  });

/** Resolve the ASM organization for the grant; also validates the token. */
export const getAsmRosterOrganization = (
  accessToken: string,
  config: AppleApiConfig = {},
): Effect.Effect<AsmRosterOrganization, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    const baseUrl = config.rosterBaseUrl ?? ASM_ROSTER_BASE_URL;
    const decoded = yield* rosterRequest(
      Schema.Struct({
        id: Schema.NonEmptyString,
        name: Schema.optional(Schema.String),
        type: Schema.optional(Schema.String),
      }),
      `${baseUrl}/organization`,
      accessToken,
      config.timeoutMs ?? ASM_ROSTER_REQUEST_TIMEOUT_MS,
      config.fetch ?? globalThis.fetch,
    );

    return {
      id: decoded.id,
      ...(decoded.name ? { name: decoded.name } : {}),
      ...(decoded.type ? { type: decoded.type } : {}),
    };
  });

const pageUrl = (baseUrl: string, path: string, cursor: string | undefined): string => {
  const url = new URL(`${baseUrl}${path}`);
  url.searchParams.set("limit", String(ASM_ROSTER_PAGE_LIMIT));
  if (cursor) url.searchParams.set("pageToken", cursor);

  return url.toString();
};

const nextCursor = (page: {
  readonly nextPageToken?: string;
  readonly moreToFollow?: boolean;
}): string | undefined =>
  page.moreToFollow === false ? undefined : page.nextPageToken ?? undefined;

/** Page every ASM user. The listing is authoritative for removal handling. */
export const listAsmRosterUsers = (
  accessToken: string,
  config: AppleApiConfig = {},
): Effect.Effect<ReadonlyArray<AsmRosterUser>, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    const baseUrl = config.rosterBaseUrl ?? ASM_ROSTER_BASE_URL;
    const doFetch = config.fetch ?? globalThis.fetch;
    const timeoutMs = config.timeoutMs ?? ASM_ROSTER_REQUEST_TIMEOUT_MS;
    const users: AsmRosterUser[] = [];
    let cursor: string | undefined;

    for (let page = 0; page < ASM_ROSTER_MAX_PAGES; page++) {
      const decoded = yield* rosterRequest(
        RosterUsersPageSchema,
        pageUrl(baseUrl, "/users", cursor),
        accessToken,
        timeoutMs,
        doFetch,
      );

      if (users.length + decoded.users.length > ASM_ROSTER_MAX_ITEMS)
        return yield* Effect.fail(
          fail(
            "invalid_response",
            `Apple returned more than ${ASM_ROSTER_MAX_ITEMS} ASM users; roster sync is bounded.`,
          ),
        );

      users.push(...decoded.users);
      cursor = nextCursor(decoded);

      if (!cursor) return users;
    }

    return yield* Effect.fail(
      fail("invalid_response", `ASM roster pagination exceeded ${ASM_ROSTER_MAX_PAGES} pages.`),
    );
  });

/** Page every ASM class. Apple omits classes removed from ASM. */
export const listAsmRosterClasses = (
  accessToken: string,
  config: AppleApiConfig = {},
): Effect.Effect<ReadonlyArray<AsmRosterClass>, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    const baseUrl = config.rosterBaseUrl ?? ASM_ROSTER_BASE_URL;
    const doFetch = config.fetch ?? globalThis.fetch;
    const timeoutMs = config.timeoutMs ?? ASM_ROSTER_REQUEST_TIMEOUT_MS;
    const classes: AsmRosterClass[] = [];
    let cursor: string | undefined;

    for (let page = 0; page < ASM_ROSTER_MAX_PAGES; page++) {
      const decoded = yield* rosterRequest(
        RosterClassesPageSchema,
        pageUrl(baseUrl, "/classes", cursor),
        accessToken,
        timeoutMs,
        doFetch,
      );

      if (classes.length + decoded.classes.length > ASM_ROSTER_MAX_ITEMS)
        return yield* Effect.fail(
          fail(
            "invalid_response",
            `Apple returned more than ${ASM_ROSTER_MAX_ITEMS} ASM classes; roster sync is bounded.`,
          ),
        );

      classes.push(...decoded.classes);
      cursor = nextCursor(decoded);

      if (!cursor) return classes;
    }

    return yield* Effect.fail(
      fail("invalid_response", `ASM roster pagination exceeded ${ASM_ROSTER_MAX_PAGES} pages.`),
    );
  });

/** A directory user Apple's Roster API can describe. */
export type AsmDirectoryUser = {
  readonly externalId: string;
  readonly email: string;
  readonly name: string;
  readonly grade?: string;
  readonly roles: ReadonlyArray<string>;
  readonly locationIds: ReadonlyArray<string>;
};

/** A class Apple's Roster API can describe, mapped to a directory group. */
export type AsmDirectoryClass = {
  readonly externalId: string;
  readonly name: string;
  readonly description?: string;
  readonly membershipExternalIds: ReadonlyArray<string>;
};

export type AsmRosterMapping = {
  readonly users: ReadonlyArray<AsmDirectoryUser>;
  readonly classes: ReadonlyArray<AsmDirectoryClass>;
  /** Records dropped because they lacked a usable identity. */
  readonly skipped: number;
  /** Duplicate user ids or addresses collapsed during normalisation. */
  readonly duplicates: number;
};

const unique = <T>(values: ReadonlyArray<T>): T[] => [...new Set(values)];

const personName = (user: AsmRosterUser, email: string): string => {
  const parts = [user.givenName, user.middleName, user.familyName].flatMap((part) => {
    const trimmed = part?.trim();

    return trimmed ? [trimmed] : [];
  });

  return parts.length ? parts.join(" ") : email || user.id;
};

/**
 * Normalise an ASM snapshot before it reaches the shared directory pipeline.
 *
 * - Users are keyed by Apple's user id. A duplicate id keeps the later record,
 *   because later pages carry the newer `dateLastModified` view.
 * - A duplicate email across two ids is a data error in ASM. The first id
 *   wins; the rest are dropped so the directory's tenant-wide email unique
 *   index is never violated.
 * - Classes keep every unique instructor/student id. Membership ordering is
 *   not meaningful, so it is de-duplicated and sorted.
 */
export const mapAsmRoster = (snapshot: AsmRosterSnapshot): AsmRosterMapping => {
  const byId = new Map<string, AsmRosterUser>();

  for (const user of snapshot.users) byId.set(user.id, user);

  const byEmail = new Map<string, AsmDirectoryUser>();
  let skipped = 0;
  let duplicates = snapshot.users.length - byId.size;

  for (const user of byId.values()) {
    const email = user.email?.trim().toLowerCase() ?? "";

    if (!email) {
      skipped++;
      continue;
    }

    if (byEmail.has(email)) {
      duplicates++;
      continue;
    }

    const roleNames = unique(
      [
        ...(user.roles ?? []),
        ...(user.roleLocationMapping ?? []).map((mapping) => mapping.roleName ?? ""),
      ].filter(Boolean),
    );

    const locationIds = unique(
      (user.roleLocationMapping ?? [])
        .map((mapping) => mapping.locationId ?? "")
        .filter(Boolean),
    );

    const mapped = {
      externalId: user.id,
      email,
      name: personName(user, email),
      roles: roleNames,
      locationIds,
      ...(user.grade?.trim() ? { grade: user.grade.trim() } : {}),
    };

    byEmail.set(email, mapped);
  }

  const classes = new Map<string, AsmDirectoryClass>();

  for (const klass of snapshot.classes) {
    const name = klass.displayName?.trim() || klass.name?.trim() || klass.number?.trim() || klass.id;

    const descriptionParts = [
      klass.number?.trim() ? `Class ${klass.number.trim()}` : undefined,
      klass.room?.trim() ? `Room ${klass.room.trim()}` : undefined,
      klass.locationId?.trim() ? `Location ${klass.locationId.trim()}` : undefined,
    ].filter((part): part is string => Boolean(part));

    const existing = classes.get(klass.id);
    const membership = unique([
      ...(existing ? [...existing.membershipExternalIds] : []),
      ...(klass.instructorIds ?? []),
      ...(klass.studentIds ?? []),
    ]).sort();

    const mapped = {
      externalId: klass.id,
      name,
      membershipExternalIds: membership,
      ...(descriptionParts.length ? { description: descriptionParts.join(" · ") } : {}),
    };

    classes.set(klass.id, mapped);
  }

  return {
    users: [...byEmail.values()],
    classes: [...classes.values()],
    skipped,
    duplicates,
  };
};
