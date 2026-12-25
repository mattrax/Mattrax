import { Effect } from "effect";
import type { ApiError } from "./api";
import { hostedLimits, isHosted, tenantLimit } from "./billing";
import { DAY, decodeBase64, nowSeconds, randomBase32 } from "./common";
import type { Handled } from "./connection";
import type { CloudRequest } from "./protocol";
import { parseApnsSign, parseHello, parseTenants } from "./protocol";
import type { AppServices } from "./runtime";
import { TenantStore } from "./tenant-store";
import { claimUrl, formatClaimCode } from "./tenants";
import { signPushCsr } from "./vendor";

export const APNS_SIGNS_PER_DAY = 20;
export const CLAIM_CODE_TTL_SECONDS = DAY;

const invalid = (type: string): Handled => ({
  reply: { error: { code: "invalid_request", message: `The ${type} body is not valid.` } },
  followUps: [],
});

const ok = (body: unknown, followUps: readonly CloudRequest[] = []): Handled => ({ reply: { ok: body }, followUps });

export const serverConnected = (keyId: string, publicKey: string) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    yield* store.recordConnected(keyId, publicKey, yield* nowSeconds);
  }) satisfies Effect.Effect<void, never, AppServices>;

export const serverDisconnected = (keyId: string) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    yield* store.recordDisconnected(keyId, yield* nowSeconds);
  }) satisfies Effect.Effect<void, never, AppServices>;

const hello = (keyId: string, body: unknown) =>
  Effect.gen(function* () {
    const input = parseHello(body);
    if (!input) return invalid("hello");
    const store = yield* TenantStore;
    const now = yield* nowSeconds;
    yield* store.recordHello(keyId, input.origin, input.version, now);
    const hosted = yield* isHosted(keyId);
    const server = yield* store.server(keyId);
    const claimed = typeof server?.owner_user_id === "string";
    let claim: string | undefined;
    if (!hosted && !claimed) {
      let code = server?.claim_code ?? null;
      if (!code || (server?.claim_expires_at ?? 0) <= now) {
        code = formatClaimCode(yield* randomBase32(8));
        yield* store.setClaimCode(keyId, code, now + CLAIM_CODE_TTL_SECONDS);
      }
      claim = yield* claimUrl(code);
    }
    return ok({ hosted, claimed, ...(claim === undefined ? null : { claim_url: claim }), limits: yield* hostedLimits(keyId) });
  });

const tenants = (keyId: string, body: unknown) =>
  Effect.gen(function* () {
    const snapshot = parseTenants(body);
    if (!snapshot) return invalid("tenants");
    const store = yield* TenantStore;
    const now = yield* nowSeconds;
    const live = new Set((yield* store.tenantsOf(keyId)).filter((tenant) => !tenant.deleted).map((tenant) => tenant.tenant_id));
    yield* store.replaceTenants(keyId, snapshot, now);
    yield* store.touch(keyId, now);
    const followUps: CloudRequest[] = [];
    if (yield* isHosted(keyId)) {
      for (const tenant of snapshot) {
        if (tenant.deleted || live.has(tenant.id)) continue;
        followUps.push({ type: "set_limit", body: { tenant_id: tenant.id, limit: yield* tenantLimit(keyId, tenant.id) } });
      }
    }
    return ok({}, followUps);
  });

const apnsSign = (keyId: string, body: unknown, reserve: Effect.Effect<boolean>) =>
  Effect.gen(function* () {
    const input = parseApnsSign(body);
    const csr = input ? decodeBase64(input.csr) : null;
    if (!input || !csr) return invalid("apns_sign");
    if (!(yield* reserve)) {
      return { reply: { error: { code: "rate_limited", message: "Too many APNs signings today" } }, followUps: [] } satisfies Handled;
    }
    const store = yield* TenantStore;
    yield* store.touch(keyId, yield* nowSeconds);
    const plist = yield* signPushCsr(csr);
    return ok({ plist: new TextDecoder().decode(plist) });
  });

export const handleServerRequest = (keyId: string, type: string, body: unknown, reserveApns: Effect.Effect<boolean>) =>
  Effect.gen(function* () {
    switch (type) {
      case "hello":
        return yield* hello(keyId, body);
      case "tenants":
        return yield* tenants(keyId, body);
      case "apns_sign":
        return yield* apnsSign(keyId, body, reserveApns);
      default:
        return { reply: { error: { code: "unknown_type", message: `Unknown request type ${type}.` } }, followUps: [] } satisfies Handled;
    }
  }).pipe(
    Effect.catch((error: ApiError) => Effect.succeed<Handled>({ reply: { error: { code: error.code, message: error.message } }, followUps: [] })),
  ) satisfies Effect.Effect<Handled, never, AppServices>;
