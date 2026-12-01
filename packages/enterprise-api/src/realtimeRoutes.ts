import type { Schema } from "effect";
import { Effect, Stream } from "effect";
import type { HttpServerRequest } from "effect/http";
import { HttpRouter, HttpServerResponse } from "effect/http";
import { asc, and, desc, eq, gt } from "drizzle-orm";
import { Db, hasMfaFactor, schema as s } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import {
  EnterpriseAuth,
  REALTIME_SSE_CONTENT_TYPE,
  REALTIME_SSE_HEARTBEAT,
  encodeRealtimeSseEvent,
  encodeRealtimeTokenFrame,
  realtimeCursorFrom,
  realtimeEventFromRow,
} from "@mattrax/enterprise-domain";
import { hasPermission } from "@mattrax/enterprise-domain";
import type { HeaderRecord, RealtimeEvent } from "@mattrax/enterprise-domain";
import { loadTenantAccess } from "@mattrax/enterprise-identity";
import { signToken, verifyToken } from "@mattrax/enterprise-tokens";
import { catchCausePreservingInterrupts } from "./errorBoundary.js";
import { authorizeTenantPermission } from "./tenantAuthorization.js";

/**
 * Authenticated, tenant-scoped realtime invalidation over Server-Sent Events.
 *
 * ## Why a bounded stream
 *
 * Cloudflare Workers cannot hold a WebSocket without Durable Objects, and the
 * deployment has no Durable Object binding. A long-lived HTTP response is
 * possible but ties an isolate (and a MySQL connection) to one idle browser for
 * an unbounded time, which is a poor neighbour on a shared isolate and hides
 * failures behind a silently dead socket. Each stream therefore lives for at
 * most {@link REALTIME_MAX_CONNECTION_MS} (25 seconds) and the browser
 * reconnects with its cursor. The trade-off is one extra request every 25s per
 * open dashboard tab (about 2.4 requests/minute); in exchange disconnect
 * detection is immediate, no connection state is pinned to an isolate, and a
 * deploy or crash cannot leave a zombie subscription.
 *
 * ## Bounds
 *
 * - One stream per request; no fan-out to other users or tabs.
 * - At most {@link REALTIME_MAX_EVENTS_PER_POLL} rows per poll, so one query
 *   cannot materialise a backlog.
 * - At most {@link REALTIME_MAX_EVENTS_PER_CONNECTION} events per connection;
 *   the stream then ends and the client resumes from its cursor.
 * - Polls every {@link REALTIME_POLL_INTERVAL_MS} and emits a comment frame so
 *   proxies flush and the browser sees liveness.
 * - No payload beyond kind/deviceId/protocol/at (see enterprise-domain).
 *
 * ## Authorisation
 *
 * The caller must be a verified account, a member of the tenant, not blocked by
 * a tenant MFA requirement, and hold `devices.read` (both in the role and in a
 * narrowed API token's scopes). A tenant-bound token cannot read another
 * tenant, and a missing membership is reported as 404 so tenant existence is
 * not probeable. Every query is also scoped by `organization_id`; a cursor
 * cannot cross tenants because it is only ever compared inside that scope.
 *
 * ## Reconnects
 *
 * Full authorization is expensive to repeat every 25 seconds, so an allowed
 * cookie session receives a short-lived signed stream token as the first SSE
 * frame. Reconnects present it as `?token=` and the route verifies the
 * signature, expiry and signed tenant, then checks the account revision and
 * membership. The token never leaves the stream and the page URL, and a
 * revoked (revision-bumped), disabled or removed account is rejected on the
 * next reconnect. A token that fails any check falls back to full
 * authorization, so it can never grant more than the caller currently holds.
 */

export const REALTIME_POLL_INTERVAL_MS = 2_500;

/**
 * How long one stream token may be reused for reconnects.
 *
 * A connection lives at most 25 seconds, so a five-minute token serves about
 * twelve reconnects before the client falls back to full authentication once.
 * Every reconnect still re-checks the session row, role permission, tenant-wide
 * MFA requirement and account revision, so a revoked session, removed
 * membership, demoted role or disabled account takes effect immediately. No
 * token outlives this window.
 */
export const REALTIME_STREAM_TOKEN_TTL_MS = 5 * 60_000;

/** A little under Cloudflare's practical patience for an idle response. */
export const REALTIME_MAX_CONNECTION_MS = 25_000;

export const REALTIME_MAX_EVENTS_PER_CONNECTION = 200;

/** One poll never reads more than this many rows. */
export const REALTIME_MAX_EVENTS_PER_POLL = 100;

const encoder = new TextEncoder();

const headerValue = (headers: HeaderRecord, name: string): string | undefined => {
  const value = headers[name.toLowerCase()] ?? headers[name];

  return Array.isArray(value) ? value[0] : value;
};

const json = (body: Schema.Json, status = 200) => HttpServerResponse.jsonUnsafe(body, { status });

export type RealtimeAuthorization =
  | {
      readonly allowed: true;
      readonly accountId: string;
      readonly authRevision: string;
      readonly sessionId: string | null;
      readonly credential: "session" | "api-token" | "oauth" | "stream-token";
    }
  | { readonly allowed: false; readonly status: 401 | 403 | 404; readonly message: string };

/**
 * Authorise a tenant stream.
 *
 * Exported so boundary tests can drive it with a fake auth service and database
 * instead of standing up the HTTP router.
 */
export const authorizeRealtimeTenant = (input: {
  readonly db: EnterpriseDb;
  readonly auth: EnterpriseAuth["Service"];
  readonly tenantId: string;
  readonly headers: HeaderRecord;
}): Effect.Effect<RealtimeAuthorization, never> =>
  // A stream is a safe GET; the shared helper keeps the same verified-account,
  // membership, credential-ceiling and tenant-MFA rules as every other route.
  authorizeTenantPermission({
    db: input.db,
    auth: input.auth,
    tenantId: input.tenantId,
    request: { headers: input.headers },
    permission: "devices.read",
    action: "receive live updates",
  });

export type RealtimeStreamToken = {
  readonly accountId: string;
  readonly tenantId: string;
  readonly authRevision: string;
  readonly sessionId: string;
  readonly expiresAt: number;
};

/**
 * Mint a stream token for a verified session.
 *
 * It is signed rather than stored, so a reconnect is one HMAC verification and
 * two indexed lookups (account revision and membership) instead of resolving
 * the session, tenant access and role permissions again.
 */
export const signRealtimeStreamToken = (input: {
  readonly secret: string;
  readonly accountId: string;
  readonly tenantId: string;
  readonly authRevision: string;
  readonly sessionId: string;
  readonly now?: number;
  readonly ttlMs?: number;
}): Effect.Effect<{ readonly token: string; readonly expiresAt: number }, unknown> =>
  Effect.gen(function* () {
    const expiresAt = (input.now ?? Date.now()) + (input.ttlMs ?? REALTIME_STREAM_TOKEN_TTL_MS);

    const token = yield* signToken(input.secret, {
      purpose: "realtime-stream",
      sub: input.accountId,
      // The base token contract carries an email; a stream credential is never
      // shown or emailed, so it stays empty.
      email: "",
      exp: expiresAt,
      tenantId: input.tenantId,
      ver: input.authRevision,
      sid: input.sessionId,
    });

    return { token, expiresAt };
  });

/**
 * Verify a stream token for one tenant.
 *
 * Signature, purpose, expiry and the signed tenant must all hold. Anything
 * else is reported as no token, so the handler falls back to the normal
 * authorization instead of trusting a stale or forged value.
 */
export const verifyRealtimeStreamToken = (
  secret: string,
  token: string,
  tenantId: string,
  now: number = Date.now(),
): Effect.Effect<RealtimeStreamToken | undefined> =>
  verifyToken(secret, token, "realtime-stream").pipe(
    Effect.map((payload) =>
      payload.tenantId === tenantId && payload.exp > now
        ? {
            accountId: payload.sub,
            tenantId: payload.tenantId,
            authRevision: payload.ver,
            sessionId: payload.sid,
            expiresAt: payload.exp,
          }
        : undefined,
    ),
    Effect.catch(() => Effect.succeed(undefined)),
  );

/**
 * Authorize a reconnect from its stream token.
 *
 * Two indexed reads remain: the account row proves the credential revision has
 * not changed (logout, password/security change or disable), and the
 * membership row proves the caller is still in the tenant. Neither query can
 * cross tenants because both are scoped by the signed tenant id.
 */
export const authorizeRealtimeStreamToken = (input: {
  readonly db: EnterpriseDb;
  readonly secret: string;
  readonly tenantId: string;
  readonly token: string;
  readonly now?: number;
}): Effect.Effect<RealtimeAuthorization, never> =>
  Effect.gen(function* () {
    const verified = yield* verifyRealtimeStreamToken(
      input.secret,
      input.token,
      input.tenantId,
      input.now,
    );

    if (!verified)
      return {
        allowed: false,
        status: 401,
        message: "Sign in to receive live updates.",
      } as const;

    const at = input.now ?? Date.now();

    const accounts = yield* input.db
      .select({
        disabled: s.account.disabled,
        emailVerified: s.account.emailVerified,
        authRevision: s.account.authRevision,
        totpEnabled: s.account.totpEnabled,
        passkeyEnabled: s.account.passkeyEnabled,
      })
      .from(s.account)
      .where(eq(s.account.id, verified.accountId))
      .limit(1);

    const sessions = yield* input.db
      .select({ expiresAt: s.authSessions.expiresAt })
      .from(s.authSessions)
      .where(
        and(
          eq(s.authSessions.sessionId, verified.sessionId),
          eq(s.authSessions.subjectId, verified.accountId),
        ),
      )
      .limit(1);

    const account = accounts[0];
    const session = sessions[0];

    if (!account || account.disabled || !account.emailVerified)
      return {
        allowed: false,
        status: 401,
        message: "Sign in to receive live updates.",
      } as const;

    if (account.authRevision !== verified.authRevision)
      return {
        allowed: false,
        status: 401,
        message: "Your session changed. Reconnect to continue.",
      } as const;

    // Binding to the session id honours an explicit single-session revoke,
    // which does not bump authRevision.
    if (!session || Number(session.expiresAt) <= at)
      return {
        allowed: false,
        status: 401,
        message: "Sign in to receive live updates.",
      } as const;

    const tenantAccess = yield* loadTenantAccess(input.db, verified.accountId, verified.tenantId);

    if (!tenantAccess)
      return { allowed: false, status: 404, message: "Tenant not found" } as const;

    if (tenantAccess.organization.requireMfa && !hasMfaFactor(account))
      return {
        allowed: false,
        status: 403,
        message:
          "This tenant requires multi-factor authentication. Add a passkey or authenticator app to your account first.",
      } as const;

    if (!hasPermission(tenantAccess.role.permissions, "devices.read"))
      return {
        allowed: false,
        status: 403,
        message: "Your role does not include the devices.read permission.",
      } as const;

    return {
      allowed: true,
      accountId: verified.accountId,
      authRevision: verified.authRevision,
      sessionId: verified.sessionId,
      credential: "stream-token",
    } as const;
  }).pipe(
    Effect.catch(() =>
      Effect.succeed({
        allowed: false,
        status: 401,
        message: "Sign in to receive live updates.",
      } as const),
    ),
  );

export type RealtimeBatch = {
  readonly events: ReadonlyArray<RealtimeEvent>;
  /** Newest sequence observed, even when the row was not decodable. */
  readonly lastSeq: number;
};

/**
 * Read the tenant's events after `after`, oldest first.
 *
 * The organisation predicate is not an optimisation: it is the isolation
 * boundary. A caller that guesses another tenant's sequence still reads nothing
 * outside its own scope.
 */
export const readRealtimeBatch = (
  db: EnterpriseDb,
  tenantId: string,
  after: number,
  limit: number = REALTIME_MAX_EVENTS_PER_POLL,
): Effect.Effect<RealtimeBatch, unknown> =>
  Effect.gen(function* () {
    const rows = yield* db
      .select({
        seq: s.realtimeEvent.seq,
        kind: s.realtimeEvent.kind,
        deviceId: s.realtimeEvent.deviceId,
        protocol: s.realtimeEvent.protocol,
        createdAt: s.realtimeEvent.createdAt,
      })
      .from(s.realtimeEvent)
      .where(and(eq(s.realtimeEvent.organizationId, tenantId), gt(s.realtimeEvent.seq, after)))
      .orderBy(asc(s.realtimeEvent.seq))
      .limit(Math.max(1, Math.min(limit, REALTIME_MAX_EVENTS_PER_POLL)));

    const events = rows.flatMap((row) => {
      const event = realtimeEventFromRow(row);

      return event ? [event] : [];
    });

    const last = rows.at(-1);

    return {
      events,
      lastSeq: last?.seq ?? after,
    };
  });

/** Newest cursor for a tenant, or 0 when it has never published an event. */
export const latestRealtimeSeq = (
  db: EnterpriseDb,
  tenantId: string,
): Effect.Effect<number, unknown> =>
  Effect.gen(function* () {
    const [row] = yield* db
      .select({ seq: s.realtimeEvent.seq })
      .from(s.realtimeEvent)
      .where(eq(s.realtimeEvent.organizationId, tenantId))
      .orderBy(desc(s.realtimeEvent.seq))
      .limit(1);

    return row?.seq ?? 0;
  });

export type RealtimeStreamOptions = {
  readonly db: EnterpriseDb;
  readonly tenantId: string;
  /** Exclusive cursor: stream rows with `seq > after`. */
  readonly after: number;
  readonly now?: () => number;
  readonly sleep?: (ms: number) => Effect.Effect<void>;
  readonly pollIntervalMs?: number;
  readonly maxConnectionMs?: number;
  readonly maxEvents?: number;
  readonly batchSize?: number;
};

/**
 * A bounded SSE byte stream.
 *
 * Ends after `maxConnectionMs` or `maxEvents`, whichever comes first. Ending is
 * normal (not an error): the client reconnects with the newest cursor it saw.
 */
export const realtimeEventStream = (
  options: RealtimeStreamOptions,
): Stream.Stream<Uint8Array, unknown, never> => {
  const now = options.now ?? Date.now;
  const sleep = options.sleep ?? ((ms: number) => Effect.sleep(ms));
  const pollIntervalMs = options.pollIntervalMs ?? REALTIME_POLL_INTERVAL_MS;
  const maxConnectionMs = options.maxConnectionMs ?? REALTIME_MAX_CONNECTION_MS;
  const maxEvents = options.maxEvents ?? REALTIME_MAX_EVENTS_PER_CONNECTION;
  const batchSize = options.batchSize ?? REALTIME_MAX_EVENTS_PER_POLL;
  const startedAt = now();

  return Stream.unfold<
    { readonly cursor: number; readonly sent: number },
    Uint8Array,
    unknown,
    never
  >({ cursor: options.after, sent: 0 }, (state) =>
    Effect.gen(function* () {
      if (now() - startedAt >= maxConnectionMs || state.sent >= maxEvents) return undefined;

      const batch = yield* readRealtimeBatch(options.db, options.tenantId, state.cursor, batchSize);

      if (batch.events.length === 0) {
        // An idle poll still writes a comment frame: a proxy must not buffer
        // an empty stream, and the browser uses it to prove liveness.
        yield* sleep(pollIntervalMs);

        return [
          encoder.encode(REALTIME_SSE_HEARTBEAT),
          { cursor: batch.lastSeq, sent: state.sent },
        ] as const;
      }

      return [
        encoder.encode(batch.events.map(encodeRealtimeSseEvent).join("")),
        { cursor: batch.lastSeq, sent: state.sent + batch.events.length },
      ] as const;
    }),
  );
};

export type RealtimeRoutesOptions = Omit<RealtimeStreamOptions, "db" | "tenantId" | "after"> & {
  /**
   * Signs short-lived stream tokens so reconnects skip session and credential
   * resolution. Without a secret the route keeps requiring full authorization
   * per connection, which is the safe behaviour for tests and self-host setups
   * that have not configured one.
   */
  readonly authSecret?: string;
};

/**
 * `GET /api/v1/tenants/:tenantId/realtime`
 *
 * Resume cursor precedence: `Last-Event-ID` (sent by the browser after a drop),
 * then `?after=` (used by our own subscriber, which owns backoff). With no
 * cursor the stream starts at the tenant's current head so a first connection
 * does not replay the whole day.
 */
export const realtimeHandler =
  (options: RealtimeRoutesOptions = {}) =>
  (request: HttpServerRequest.HttpServerRequest) =>
    Effect.gen(function* () {
      const params = yield* HttpRouter.params;
      const tenantId = params.tenantId?.trim();

      if (!tenantId) return json({ error: "Missing tenant" }, 400);

      const url = new URL(request.url, "http://localhost");

      const cursor = realtimeCursorFrom({
        header: headerValue(request.headers, "last-event-id"),
        query: url.searchParams.get("after"),
      });

      if (cursor.kind === "invalid") return json({ error: "Invalid realtime cursor" }, 400);

      const db = yield* Db;
      const auth = yield* EnterpriseAuth;

      const token = url.searchParams.get("token")?.trim() || undefined;

      const fullAuthorization = () =>
        authorizeRealtimeTenant({ db, auth, tenantId, headers: request.headers });

      let authorization = token && options.authSecret
        ? yield* authorizeRealtimeStreamToken({
            db,
            secret: options.authSecret,
            tenantId,
            token,
          })
        : yield* fullAuthorization();

      // A stale, revoked or forged token is never trusted, but the browser may
      // still hold a valid session. Fall back to the full check (which also
      // enforces tenant isolation) rather than failing the tab outright.
      if (token && options.authSecret && !authorization.allowed)
        authorization = yield* fullAuthorization();

      if (!authorization.allowed)
        return json({ error: authorization.message }, authorization.status);

      // Only a cookie session can receive a token; API/OAuth callers cannot
      // open an EventSource, and a token reconnect must not mint another one.
      const sessionId = authorization.sessionId;
      const minted =
        options.authSecret && authorization.credential === "session" && sessionId
          ? yield* signRealtimeStreamToken({
              secret: options.authSecret,
              accountId: authorization.accountId,
              tenantId,
              authRevision: authorization.authRevision,
              sessionId,
            })
          : undefined;

      const after =
        cursor.kind === "valid" ? cursor.cursor : yield* latestRealtimeSeq(db, tenantId);

      const { authSecret: _authSecret, ...streamOptions } = options;
      const stream = realtimeEventStream({ ...streamOptions, db, tenantId, after });

      // The token is delivered inside the stream, never in the first request's
      // URL. Reconnects present it as a query parameter, which is the only
      // place an EventSource can carry it.
      const body = minted
        ? Stream.concat(Stream.make(encoder.encode(encodeRealtimeTokenFrame(minted.token))), stream)
        : stream;

      return HttpServerResponse.stream(body, {
        headers: {
          "content-type": REALTIME_SSE_CONTENT_TYPE,
          // A shared cache must never store another tenant's events, and a
          // transforming proxy must not buffer the stream.
          "cache-control": "no-store, no-transform",
          "x-accel-buffering": "no",
        },
      });
    }).pipe(
      catchCausePreservingInterrupts((cause) =>
        Effect.gen(function* () {
          yield* Effect.logError("Realtime stream failed", cause);

          return json({ error: "Realtime stream failed" }, 500);
        }),
      ),
    );

export const realtimeRoutes = (options: RealtimeRoutesOptions = {}) =>
  HttpRouter.add("GET", "/api/v1/tenants/:tenantId/realtime", realtimeHandler(options));
