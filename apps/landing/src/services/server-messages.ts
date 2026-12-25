import { Effect } from "effect";
import type { ApiError } from "./api";
import { endPurgedBilling, hostedLimit, hostedLimits, isHosted } from "./billing";
import { DAY, decodeBase64, nowSeconds, randomBase32 } from "./common";
import type { RequestOutcome } from "./connections";
import { BurstLimit, OriginProbe } from "./platform";
import type { CloudRequest } from "./protocol";
import { MAX_SERVER_ACCESS_ENTRIES, parseApnsSign, parseHello, parseTenants } from "./protocol";
import type { AppServices } from "./runtime";
import { TenantStore } from "./tenant-store";
import { CLAIM_CODE_LENGTH, claimUrl, formatClaimCode } from "./tenants";
import { signPushCsr } from "./vendor";

export const APNS_SIGNS_PER_DAY = 20;
export const CLAIM_CODE_TTL_SECONDS = DAY;

export interface MessageResult {
  readonly reply: RequestOutcome;
  readonly followUps: readonly CloudRequest[];
  readonly after?: Effect.Effect<void, never, AppServices>;
}

export interface MessageContext {
  readonly reserveApns: Effect.Effect<boolean>;
  readonly ip: string | null;
}

const failed = (code: string, message: string): MessageResult => ({ reply: { error: { code, message } }, followUps: [] });

const invalid = (type: string) => failed("invalid_request", `The ${type} body is not valid.`);

const ok = (body: unknown, followUps: readonly CloudRequest[] = [], after?: Effect.Effect<void, never, AppServices>): MessageResult =>
  after === undefined ? { reply: { ok: body }, followUps } : { reply: { ok: body }, followUps, after };

const allowIp = (prefix: string, ip: string | null) =>
  Effect.gen(function* () {
    if (ip === null) return true;
    const limiter = yield* BurstLimit;
    return yield* limiter.allow(`${prefix}:${ip}`);
  });

export const serverConnected = (keyId: string, publicKey: string, ip: string | null) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    if (!(yield* store.server(keyId)) && !(yield* allowIp("server-key-ip", ip))) return false;
    yield* store.recordConnected(keyId, publicKey, yield* nowSeconds);
    return true;
  }) satisfies Effect.Effect<boolean, never, AppServices>;

export const serverDisconnected = (keyId: string) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    yield* store.recordDisconnected(keyId, yield* nowSeconds);
  }) satisfies Effect.Effect<void, never, AppServices>;

export const serverSeen = (keyId: string) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    yield* store.touch(keyId, yield* nowSeconds);
  }) satisfies Effect.Effect<void, never, AppServices>;

export const confirmOrigin = (keyId: string, origin: string) =>
  Effect.gen(function* () {
    const probe = yield* OriginProbe;
    const store = yield* TenantStore;
    const reported = yield* probe.keyIdAt(origin);
    yield* store.setOriginConfirmed(keyId, origin, reported === keyId);
  }) satisfies Effect.Effect<void, never, AppServices>;

const hello = (keyId: string, body: unknown) =>
  Effect.gen(function* () {
    const input = parseHello(body);
    if (!input) return invalid("hello");
    const store = yield* TenantStore;
    const now = yield* nowSeconds;
    yield* store.recordHello(keyId, input.origin, input.version, now);
    const hosted = yield* isHosted(keyId);
    let server = yield* store.server(keyId);
    if (!hosted && typeof server?.owner_user_id !== "string") {
      yield* store.issueClaimCode(keyId, formatClaimCode(yield* randomBase32(CLAIM_CODE_LENGTH)), now, now + CLAIM_CODE_TTL_SECONDS);
      server = yield* store.server(keyId);
    }
    const claimed = typeof server?.owner_user_id === "string";
    const code = !hosted && !claimed ? (server?.claim_code ?? null) : null;
    const claim = code === null ? undefined : yield* claimUrl(code);
    return ok(
      { hosted, claimed, ...(claim === undefined ? null : { claim_url: claim }), limits: yield* hostedLimits(keyId) },
      [],
      confirmOrigin(keyId, input.origin),
    );
  });

const tenants = (keyId: string, body: unknown) =>
  Effect.gen(function* () {
    const snapshot = parseTenants(body);
    if (!snapshot) return invalid("tenants");
    const store = yield* TenantStore;
    const now = yield* nowSeconds;
    const live = new Set((yield* store.tenantsOf(keyId)).filter((tenant) => !tenant.deleted).map((tenant) => tenant.tenant_id));
    const purged = yield* store.replaceTenants(keyId, snapshot, now).pipe(Effect.catchTag("TooManyAccessEntries", () => Effect.succeed(null)));
    if (purged === null) {
      return failed("too_many_access_entries", `A server may publish at most ${MAX_SERVER_ACCESS_ENTRIES} access entries across its tenants.`);
    }
    yield* store.touch(keyId, now);
    const followUps: CloudRequest[] = [];
    for (const tenant of snapshot) {
      if (tenant.deleted || live.has(tenant.id)) continue;
      const limit = yield* hostedLimit(keyId, tenant.id);
      if (limit) followUps.push({ type: "set_limit", body: limit });
    }
    const server = yield* store.server(keyId);
    const after = Effect.gen(function* () {
      yield* endPurgedBilling(keyId, purged);
      if (server?.origin && server.origin_confirmed === 0) yield* confirmOrigin(keyId, server.origin);
    });
    return ok({}, followUps, after);
  });

const apnsSign = (keyId: string, body: unknown, context: MessageContext) =>
  Effect.gen(function* () {
    const input = parseApnsSign(body);
    const csr = input ? decodeBase64(input.csr) : null;
    if (!input || !csr) return invalid("apns_sign");
    if (!(yield* allowIp("apns-sign-ip", context.ip)) || !(yield* context.reserveApns)) {
      return failed("rate_limited", "Too many APNs signings today");
    }
    const store = yield* TenantStore;
    yield* store.touch(keyId, yield* nowSeconds);
    const plist = yield* signPushCsr(csr);
    return ok({ plist: new TextDecoder().decode(plist) });
  });

export const handleServerRequest = (keyId: string, type: string, body: unknown, context: MessageContext) =>
  Effect.gen(function* () {
    switch (type) {
      case "hello":
        return yield* hello(keyId, body);
      case "tenants":
        return yield* tenants(keyId, body);
      case "apns_sign":
        return yield* apnsSign(keyId, body, context);
      default:
        return failed("unknown_type", `Unknown request type ${type}.`);
    }
  }).pipe(Effect.catch((error: ApiError) => Effect.succeed(failed(error.code, error.message)))) satisfies Effect.Effect<MessageResult, never, AppServices>;
