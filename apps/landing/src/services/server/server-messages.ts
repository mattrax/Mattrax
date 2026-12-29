import { Effect } from "effect";
import type { ApiError } from "../base/api";
import { endTenantBilling, tenantUsage } from "../billing/billing";
import { isHosted } from "../platform/hosting";
import { decodeBase64 } from "../platform/common";
import type { RequestOutcome } from "../tenancy/connections";
import { BurstLimit } from "../platform/platform";
import { allowanceBody, helloReplyBody, parseApnsSign, parseHello, parsePurged, parseUsage } from "../tenancy/protocol";
import type { AppServices } from "../tenancy/runtime";
import { signPushCsr } from "../tenancy/vendor";

export const APNS_SIGNS_PER_DAY = 20;

export interface ApnsQuotaDecision {
  readonly key: string;
  readonly allowed: boolean;
  readonly nextUsed: number;
}

export const apnsQuotaKey = (nowMs: number) => `apns:${new Date(nowMs).toISOString().slice(0, 10)}`;

export const apnsQuota = (used: number, nowMs: number): ApnsQuotaDecision => ({
  key: apnsQuotaKey(nowMs),
  allowed: used < APNS_SIGNS_PER_DAY,
  nextUsed: used + 1,
});

export interface MessageResult {
  readonly reply: RequestOutcome;
  readonly origin?: string;
}

export interface MessageContext {
  readonly reserveApns: Effect.Effect<boolean>;
  readonly clientSecret: Effect.Effect<string>;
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

const hello = (keyId: string, body: unknown, context: MessageContext) =>
  Effect.gen(function* () {
    const input = parseHello(body);
    if (!input) return invalid("hello");
    return { ...ok(helloReplyBody({ hosted: yield* isHosted(keyId), client_secret: yield* context.clientSecret })), origin: input.origin };
  });

const purged = (keyId: string, body: unknown) =>
  Effect.gen(function* () {
    const input = parsePurged(body);
    if (!input) return invalid("purged");
    yield* endTenantBilling(keyId, input.tenant_id);
    return ok({});
  });

const usage = (keyId: string, body: unknown) =>
  Effect.gen(function* () {
    const input = parseUsage(body);
    if (!input) return invalid("usage");
    return ok(allowanceBody(yield* tenantUsage(keyId, input)));
  });

const apnsSign = (body: unknown, context: MessageContext) =>
  Effect.gen(function* () {
    const input = parseApnsSign(body);
    const csr = input ? decodeBase64(input.csr) : null;
    if (!input || !csr) return invalid("apns_sign");
    if (!(yield* allowIp("apns-sign-ip", context.ip)) || !(yield* context.reserveApns)) {
      return failed("rate_limited", "Too many APNs signings today");
    }
    const plist = yield* signPushCsr(csr);
    return ok({ plist: new TextDecoder().decode(plist) });
  });

export const handleServerRequest = (keyId: string, type: string, body: unknown, context: MessageContext) =>
  Effect.gen(function* () {
    switch (type) {
      case "hello":
        return yield* hello(keyId, body, context);
      case "purged":
        return yield* purged(keyId, body);
      case "usage":
        return yield* usage(keyId, body);
      case "apns_sign":
        return yield* apnsSign(body, context);
      default:
        return failed("unknown_type", `Unknown request type ${type}.`);
    }
  }).pipe(Effect.catch((error: ApiError) => Effect.succeed(failed(error.code, error.message)))) satisfies Effect.Effect<MessageResult, never, AppServices>;
