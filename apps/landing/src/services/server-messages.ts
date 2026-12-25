import { Effect } from "effect";
import type { ApiError } from "./api";
import { endTenantBilling, serverLimits } from "./billing";
import { decodeBase64, nowSeconds } from "./common";
import type { RequestOutcome } from "./connections";
import { BurstLimit, CloudKeys, ServicesConfig } from "./platform";
import { helloReplyBody, parseApnsSign, parseHello, parsePurged, parseSignedIn } from "./protocol";
import type { AppServices } from "./runtime";
import { TenantStore } from "./tenant-store";
import { freshlyIssued, verifyCloudIdToken } from "./tokens";
import { signPushCsr } from "./vendor";

export const APNS_SIGNS_PER_DAY = 20;

export interface MessageResult {
  readonly reply: RequestOutcome;
}

export interface MessageContext {
  readonly reserveApns: Effect.Effect<boolean>;
  readonly ip: string | null;
}

const failed = (code: string, message: string): MessageResult => ({ reply: { error: { code, message } } });

const invalid = (type: string) => failed("invalid_request", `The ${type} body is not valid.`);

const ok = (body: unknown): MessageResult => ({ reply: { ok: body } });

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

export const serverSeen = (keyId: string) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    yield* store.touch(keyId, yield* nowSeconds);
  }) satisfies Effect.Effect<void, never, AppServices>;

const hello = (keyId: string, body: unknown) =>
  Effect.gen(function* () {
    const input = parseHello(body);
    if (!input) return invalid("hello");
    const store = yield* TenantStore;
    yield* store.recordHello(keyId, input.origin, input.version, yield* nowSeconds);
    return ok(helloReplyBody({ limits: yield* serverLimits(keyId) }));
  });

const signedIn = (keyId: string, body: unknown) =>
  Effect.gen(function* () {
    const input = parseSignedIn(body);
    if (!input) return invalid("signed_in");
    const store = yield* TenantStore;
    const config = yield* ServicesConfig;
    const keys = yield* (yield* CloudKeys).keys;
    const now = yield* nowSeconds;
    yield* store.touch(keyId, now);
    const origin = (yield* store.server(keyId))?.origin ?? null;
    const token = yield* Effect.promise(() => verifyCloudIdToken(input.id_token, keys, new URL(config.publicUrl).origin));
    if (!origin || !token || !freshlyIssued(token.issuedAt, now) || !token.audiences.includes(origin)) {
      return failed("invalid_token", "The ID token is not a fresh Mattrax SSO ID token for this server's origin.");
    }
    yield* store.recordSignIn(token.sub, keyId, origin, now);
    return ok({});
  });

const purged = (keyId: string, body: unknown) =>
  Effect.gen(function* () {
    const input = parsePurged(body);
    if (!input) return invalid("purged");
    const store = yield* TenantStore;
    yield* store.touch(keyId, yield* nowSeconds);
    yield* endTenantBilling(keyId, input.tenant_id);
    return ok({});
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
      case "signed_in":
        return yield* signedIn(keyId, body);
      case "purged":
        return yield* purged(keyId, body);
      case "apns_sign":
        return yield* apnsSign(keyId, body, context);
      default:
        return failed("unknown_type", `Unknown request type ${type}.`);
    }
  }).pipe(Effect.catch((error: ApiError) => Effect.succeed(failed(error.code, error.message)))) satisfies Effect.Effect<MessageResult, never, AppServices>;
