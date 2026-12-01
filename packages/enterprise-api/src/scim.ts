import { and, eq } from "drizzle-orm";
import { DateTime, Effect, Layer, Option, Schema } from "effect";
import type { HttpServerRequest } from "effect/http";
import { HttpRouter, HttpServerResponse } from "effect/http";
import { Db, schema } from "@mattrax/enterprise-core";
import { catchCausePreservingInterrupts } from "./errorBoundary.js";
import { SCIM_DEFAULT_PAGE_SIZE, ScimOperations } from "./scimOperations.js";
import type {
  ScimGroup,
  ScimGroupMember,
  ScimGroupMembershipOperation,
  ScimUser,
  ScimUserPatchInstruction,
} from "./scimOperations.js";

const json = (body: Schema.Json, status = 200) => HttpServerResponse.jsonUnsafe(body, { status });

type ScimErrorBody = {
  schemas: ReadonlyArray<string>;
  status: string;
  scimType?: string;
  detail: string;
};

const scimError = (status: number, detail: string, scimType?: string) => {
  const body: ScimErrorBody = {
    schemas: ["urn:ietf:params:scim:api:messages:2.0:Error"],
    status: String(status),
    detail,
  };

  if (scimType) body.scimType = scimType;

  return json(body, status);
};

/** Malformed JSON is a client error, not an internal failure. */
const readJson = (request: HttpServerRequest.HttpServerRequest) =>
  request.json.pipe(
    Effect.map((body) => ({ valid: true as const, body })),
    catchCausePreservingInterrupts(() =>
      Effect.succeed({ valid: false as const, body: undefined }),
    ),
  );

const sha256 = (value: string) =>
  Effect.promise(async () => {
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(value));

    return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join(
      "",
    );
  });

const now = () => DateTime.now.pipe(Effect.map(DateTime.toDate));

const iso = (value: Date | null | undefined) =>
  (value instanceof Date ? value : new Date(value ?? 0)).toISOString();

const ScimGroupMemberRef = Schema.Struct({ value: Schema.String });

const ScimPatchOperation = Schema.Struct({
  /** SCIM operation verb: `add`, `remove` or `replace`. */
  op: Schema.optional(Schema.String),
  path: Schema.optional(Schema.String),
  value: Schema.optional(Schema.Json),
});

const ScimPatch = Schema.Struct({
  Operations: Schema.optional(Schema.Array(ScimPatchOperation)),
});

const ScimUserName = Schema.Struct({
  formatted: Schema.optional(Schema.String),
  givenName: Schema.optional(Schema.String),
  familyName: Schema.optional(Schema.String),
});

/**
 * The subset of the SCIM 2.0 User resource this server provisions. Directory
 * users carry no roles, so a IdP-supplied `roles` array is ignored rather than
 * rejected; `externalId` is stored so a later sync can match the IdP object.
 */
const ScimUserPayload = Schema.Struct({
  externalId: Schema.optional(Schema.String),
  userName: Schema.optional(Schema.String),
  name: Schema.optional(ScimUserName),
});

const ScimGroupPayload = Schema.Struct({
  displayName: Schema.optional(Schema.String),
  members: Schema.optional(Schema.Array(ScimGroupMemberRef)),
});

type ScimContext = {
  readonly organizationId: string;
};

const authenticate = (request: HttpServerRequest.HttpServerRequest, tenantId: string) =>
  Effect.gen(function* () {
    const header = request.headers["authorization"] ?? "";
    const match = /^Bearer\s+(.+)$/i.exec(Array.isArray(header) ? header[0]! : header);

    if (!match) return yield* Effect.fail(scimError(401, "Missing SCIM bearer token"));
    const tokenHash = yield* sha256(match[1]);
    const db = yield* Db;

    const [token] = yield* db
      .select()
      .from(schema.scimToken)
      .where(
        and(
          eq(schema.scimToken.organizationId, tenantId),
          eq(schema.scimToken.tokenHash, tokenHash),
        ),
      )
      .limit(1);

    if (!token || token.revokedAt) return yield* Effect.fail(scimError(401, "Invalid SCIM token"));

    // An expired token is reported exactly like an unknown or revoked one so a
    // caller cannot distinguish "expired" from "wrong token".
    const timestamp = yield* now();

    if (token.expiresAt && new Date(token.expiresAt).getTime() <= timestamp.getTime())
      return yield* Effect.fail(scimError(401, "Invalid SCIM token"));

    // Throttled: an IdP polls this API for every object it provisions, so the
    // marker is refreshed at most once per interval rather than on each call.
    const lastUsedAt = token.lastUsedAt ? new Date(token.lastUsedAt).getTime() : null;

    if (lastUsedAt === null || timestamp.getTime() - lastUsedAt >= SCIM_TOKEN_TOUCH_INTERVAL_MS)
      yield* db
        .update(schema.scimToken)
        .set({ lastUsedAt: timestamp, updatedAt: timestamp })
        .where(eq(schema.scimToken.id, token.id));

    return { organizationId: token.organizationId } satisfies ScimContext;
  });

/**
 * How often a SCIM bearer token's last-used marker is written.
 *
 * An IdP calls the API for every provisioned object, so recording the marker
 * on each request would add a write to every read. A five-minute resolution is
 * enough for rotation reminders and keeps the read path read-mostly.
 */
export const SCIM_TOKEN_TOUCH_INTERVAL_MS = 5 * 60 * 1000;

/**
 * Read a numeric SCIM list parameter. Invalid values fall back to the default
 * instead of failing the request, which is what IdPs expect for count and
 * startIndex.
 */
const pageParam = (value: string | null, fallback: number): number => {
  if (value === null || value.trim() === "") return fallback;

  const parsed = Number(value);

  if (!Number.isInteger(parsed) || parsed < 0) return fallback;

  return parsed;
};

const parsePath = (request: HttpServerRequest.HttpServerRequest) => {
  try {
    const path = new URL(request.url, "http://localhost").pathname;
    const match = /^\/scim\/v2\/([^/]+)(?:\/(Users|Groups)(?:\/([^/]+))?)?$/.exec(path);

    if (!match) return { kind: "not_found" } as const;

    return {
      kind: "ok",
      tenantId: decodeURIComponent(match[1]),
      resource: match[2],
      id: match[3] === undefined ? undefined : decodeURIComponent(match[3]),
    } as const;
  } catch {
    return {
      kind: "invalid",
      response: scimError(400, "Malformed SCIM path", "invalidSyntax"),
    } as const;
  }
};

/**
 * SCIM renders a tenant directory person. There is no role, membership or
 * credential here: directory users never sign in.
 */
const userResource = (user: ScimUser) => ({
  schemas: ["urn:ietf:params:scim:schemas:core:2.0:User"],
  id: user.id,
  userName: user.email,
  ...(user.externalId ? { externalId: user.externalId } : {}),
  name: { formatted: user.name, givenName: user.name },
  emails: [{ value: user.email, primary: true }],
  active: !user.disabled,
  meta: {
    resourceType: "User",
    created: iso(user.createdAt),
    lastModified: iso(user.updatedAt),
  },
});

const groupResource = (group: ScimGroup, members: ReadonlyArray<ScimGroupMember>) => ({
  schemas: ["urn:ietf:params:scim:schemas:core:2.0:Group"],
  id: group.id,
  displayName: group.name,
  members: members.map((member) => ({
    value: member.userId,
    display: member.email,
    type: "User",
  })),
  meta: {
    resourceType: "Group",
    created: iso(group.createdAt),
    lastModified: iso(group.updatedAt),
  },
});

/**
 * Decode SCIM user PATCH paths onto domain instructions. Unknown paths are
 * ignored exactly as before; the operations layer owns conflict and validation
 * rules.
 */
const decodeUserPatch = (patch: typeof ScimPatch.Type): ReadonlyArray<ScimUserPatchInstruction> => {
  const operations = Array.isArray(patch.Operations) ? patch.Operations : [];
  const decoded: Array<ScimUserPatchInstruction> = [];

  for (const operation of operations) {
    const path = String(operation.path ?? "").toLowerCase();
    const value = operation.value;

    if (path === "active") decoded.push({ type: "active", active: Boolean(value) });

    if (path === "name.givenname" || path === "name.formatted" || path === "displayname")
      decoded.push({ type: "name", name: String(value ?? "") });

    if (path === "username") decoded.push({ type: "userName", userName: String(value ?? "") });
  }

  return decoded;
};

type DecodedGroupPatch =
  | { readonly ok: true; readonly operations: ReadonlyArray<ScimGroupMembershipOperation> }
  | { readonly ok: false; readonly response: ReturnType<typeof json> };

/**
 * Decode the group PATCH envelope before the operations layer opens a
 * transaction, so an unsupported operation cannot partially apply membership.
 */
const decodeGroupPatch = (patch: typeof ScimPatch.Type): DecodedGroupPatch => {
  const operations = (patch.Operations ?? []).filter((operation) => {
    if (operation.path?.toLowerCase() === "members") return true;

    // Some IdPs omit `path` for a members update.
    if (operation.path !== undefined && operation.path !== null) return false;

    return Option.isSome(
      Schema.decodeUnknownOption(Schema.Array(ScimGroupMemberRef))(operation.value),
    );
  });

  const decoded: Array<ScimGroupMembershipOperation> = [];

  for (const operation of operations) {
    const op = operation.op?.trim().toLowerCase() ?? "replace";

    if (op !== "add" && op !== "remove" && op !== "replace")
      return {
        ok: false,
        response: scimError(
          400,
          `Unsupported group patch operation "${operation.op}"`,
          "invalidValue",
        ),
      };

    const members = Option.getOrUndefined(
      Schema.decodeUnknownOption(Schema.Array(ScimGroupMemberRef))(operation.value),
    );

    if (!members)
      return {
        ok: false,
        response: scimError(400, "A members operation needs an array value", "invalidValue"),
      };

    decoded.push({ op, members });
  }

  return { ok: true, operations: decoded };
};

const handler = (request: HttpServerRequest.HttpServerRequest) =>
  Effect.gen(function* () {
    const parsed = parsePath(request);

    if (parsed.kind === "invalid") return parsed.response;
    if (parsed.kind === "not_found") return scimError(404, "Unknown SCIM endpoint");

    const ctx = yield* authenticate(request, parsed.tenantId).pipe(
      Effect.catch((error) =>
        // Authentication failures are pre-built SCIM responses; anything else
        // (such as a database outage) must reach the 500 handler instead of
        // being mistaken for a context object.
        HttpServerResponse.isHttpServerResponse(error) ? Effect.succeed(error) : Effect.fail(error),
      ),
    );

    if (HttpServerResponse.isHttpServerResponse(ctx)) return ctx;

    const operations = yield* ScimOperations;

    return yield* Effect.gen(function* () {
      if (!parsed.resource) {
        return json({
          schemas: ["urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig"],
          patch: { supported: true },
          bulk: { supported: false, maxOperations: 0, maxPayloadSize: 0 },
          filter: { supported: false, maxResults: 200 },
          changePassword: { supported: false },
          sort: { supported: false },
          etag: { supported: false },
          authenticationSchemes: [
            { type: "oauthbearertoken", name: "Bearer token", primary: true },
          ],
        });
      }

      const method = request.method;

      if (parsed.resource === "Users" && !parsed.id) {
        if (method === "GET") {
          const query = new URL(request.url, "http://localhost").searchParams;
          const startIndex = Math.max(1, pageParam(query.get("startIndex"), 1));
          const count = pageParam(query.get("count"), SCIM_DEFAULT_PAGE_SIZE);

          const page = yield* operations.listUsers({
            organizationId: ctx.organizationId,
            startIndex,
            count,
          });

          return json({
            schemas: ["urn:ietf:params:scim:api:messages:2.0:ListResponse"],
            totalResults: page.total,
            startIndex,
            itemsPerPage: page.items.length,
            Resources: page.items.map(userResource),
          });
        }

        if (method === "POST") {
          const body = yield* readJson(request);

          if (!body.valid)
            return scimError(400, "Request body must be valid JSON", "invalidSyntax");

          const payload = Option.getOrUndefined(
            Schema.decodeUnknownOption(ScimUserPayload)(body.body),
          );

          if (!payload) return scimError(400, "Invalid SCIM user payload", "invalidValue");

          const created = yield* operations.createUser({
            organizationId: ctx.organizationId,
            ...payload,
          });

          return json(userResource(created.user), created.created ? 201 : 200);
        }

        return scimError(405, "Method not allowed");
      }

      if (parsed.resource === "Users" && parsed.id) {
        if (method === "GET") {
          const found = yield* operations.getUser({
            organizationId: ctx.organizationId,
            userId: parsed.id,
          });

          return found ? json(userResource(found)) : scimError(404, "User not found");
        }

        if (method === "PATCH") {
          const body = yield* readJson(request);

          if (!body.valid)
            return scimError(400, "Request body must be valid JSON", "invalidSyntax");

          const payload = Option.getOrUndefined(Schema.decodeUnknownOption(ScimPatch)(body.body));

          if (!payload) return scimError(400, "Invalid SCIM patch", "invalidValue");

          const updated = yield* operations.patchUser({
            organizationId: ctx.organizationId,
            userId: parsed.id,
            operations: decodeUserPatch(payload),
          });

          return json(userResource(updated));
        }

        if (method === "DELETE") {
          yield* operations.deleteUser({
            organizationId: ctx.organizationId,
            userId: parsed.id,
          });

          return HttpServerResponse.empty({ status: 204 });
        }

        return scimError(405, "Method not allowed");
      }

      if (parsed.resource === "Groups" && !parsed.id) {
        if (method === "GET") {
          const query = new URL(request.url, "http://localhost").searchParams;
          const startIndex = Math.max(1, pageParam(query.get("startIndex"), 1));
          const count = pageParam(query.get("count"), SCIM_DEFAULT_PAGE_SIZE);

          const page = yield* operations.listGroups({
            organizationId: ctx.organizationId,
            startIndex,
            count,
          });

          return json({
            schemas: ["urn:ietf:params:scim:api:messages:2.0:ListResponse"],
            totalResults: page.total,
            startIndex,
            itemsPerPage: page.items.length,
            Resources: page.items.map(({ group, members }) => groupResource(group, members)),
          });
        }

        if (method === "POST") {
          const body = yield* readJson(request);

          if (!body.valid)
            return scimError(400, "Request body must be valid JSON", "invalidSyntax");

          const payload = Option.getOrUndefined(
            Schema.decodeUnknownOption(ScimGroupPayload)(body.body),
          );

          if (!payload) return scimError(400, "Invalid SCIM group payload", "invalidValue");

          const created = yield* operations.createGroup({
            organizationId: ctx.organizationId,
            ...payload,
          });

          return json(groupResource(created.group, created.members), 201);
        }

        return scimError(405, "Method not allowed");
      }

      if (parsed.resource === "Groups" && parsed.id) {
        if (method === "GET") {
          const found = yield* operations.getGroup({
            organizationId: ctx.organizationId,
            groupId: parsed.id,
          });

          return found
            ? json(groupResource(found.group, found.members))
            : scimError(404, "Group not found");
        }

        if (method === "PATCH") {
          const parsedBody = yield* readJson(request);

          if (!parsedBody.valid)
            return scimError(400, "Request body must be valid JSON", "invalidSyntax");

          const patch = Option.getOrUndefined(
            Schema.decodeUnknownOption(ScimPatch)(parsedBody.body),
          );

          if (!patch) return scimError(400, "Invalid SCIM patch", "invalidValue");

          const decoded = decodeGroupPatch(patch);

          if (!decoded.ok) return decoded.response;

          const updated = yield* operations.patchGroup({
            organizationId: ctx.organizationId,
            groupId: parsed.id,
            operations: decoded.operations,
          });

          return json(groupResource(updated.group, updated.members));
        }

        if (method === "DELETE") {
          yield* operations.deleteGroup({
            organizationId: ctx.organizationId,
            groupId: parsed.id,
          });

          return HttpServerResponse.empty({ status: 204 });
        }

        return scimError(405, "Method not allowed");
      }

      return scimError(404, "Unknown SCIM endpoint");
    });
  }).pipe(
    Effect.catchTag("ScimOperationError", (error) =>
      Effect.succeed(scimError(error.status, error.detail, error.scimType)),
    ),
    Effect.catchTag("ScimInfrastructureError", (error) =>
      Effect.logError("SCIM request failed", error.cause).pipe(
        Effect.as(scimError(500, "SCIM request failed")),
      ),
    ),
    catchCausePreservingInterrupts((cause) =>
      Effect.logError("SCIM request failed", cause).pipe(
        Effect.as(scimError(500, "SCIM request failed")),
      ),
    ),
  );

/**
 * Exported for boundary tests, which drive the route with an injected `Db`
 * instead of standing up the HTTP router.
 */
export const scimHandler = handler;

export const scimRoutes = Layer.mergeAll(
  HttpRouter.add("GET", "/scim/v2/:tenantId", handler),
  HttpRouter.add("GET", "/scim/v2/:tenantId/Users", handler),
  HttpRouter.add("POST", "/scim/v2/:tenantId/Users", handler),
  HttpRouter.add("GET", "/scim/v2/:tenantId/Users/:id", handler),
  HttpRouter.add("PATCH", "/scim/v2/:tenantId/Users/:id", handler),
  HttpRouter.add("DELETE", "/scim/v2/:tenantId/Users/:id", handler),
  HttpRouter.add("GET", "/scim/v2/:tenantId/Groups", handler),
  HttpRouter.add("POST", "/scim/v2/:tenantId/Groups", handler),
  HttpRouter.add("GET", "/scim/v2/:tenantId/Groups/:id", handler),
  HttpRouter.add("PATCH", "/scim/v2/:tenantId/Groups/:id", handler),
  HttpRouter.add("DELETE", "/scim/v2/:tenantId/Groups/:id", handler),
).pipe(Layer.provideMerge(ScimOperations.layer));
