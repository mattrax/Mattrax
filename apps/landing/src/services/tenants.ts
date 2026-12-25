import { Effect } from "effect";
import { Forbidden } from "./api";
import { isHosted, limitFor, serverLimits } from "./billing";
import { invalidRequest, MINUTE, normaliseCode, nowSeconds, tooManyRequests } from "./common";
import type { MattraxAccount } from "./matching";
import { BurstLimit, ServicesConfig } from "./platform";
import type { ServerRow } from "./tenant-store";
import { TenantStore } from "./tenant-store";

export const TENANTS_WRITE = "tenants:write";
export const CONNECTED_WITHIN_SECONDS = 2 * MINUTE;
export const CLAIM_CODE_LENGTH = 12;

export const isConnected = (server: ServerRow, now: number) => server.last_seen_at >= now - CONNECTED_WITHIN_SECONDS;

export interface TenantView {
  readonly server_key: string;
  readonly tenant_id: string;
  readonly name: string;
  readonly deleted: boolean;
  readonly origin: string | null;
  readonly origin_confirmed: boolean;
  readonly connected: boolean;
  readonly hosted: boolean;
  readonly permissions: readonly string[];
  readonly subscription: string | null;
  readonly enrollment_limit: number | null;
}

export const myTenants = (account: MattraxAccount) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const now = yield* nowSeconds;
    const tenants: TenantView[] = [];
    for (const entry of yield* store.accessFor(account)) {
      const tenant = yield* store.tenant(entry.server_key, entry.tenant_id);
      const server = yield* store.server(entry.server_key);
      if (!tenant || !server) continue;
      tenants.push({
        server_key: entry.server_key,
        tenant_id: entry.tenant_id,
        name: tenant.name,
        deleted: tenant.deleted === 1,
        origin: server.origin,
        origin_confirmed: server.origin_confirmed === 1,
        connected: isConnected(server, now),
        hosted: yield* isHosted(entry.server_key),
        permissions: entry.permissions,
        subscription: tenant.subscription_status,
        enrollment_limit: limitFor(yield* serverLimits(entry.server_key), entry.tenant_id),
      });
    }
    return tenants.sort((a, b) => a.name.localeCompare(b.name) || a.server_key.localeCompare(b.server_key) || a.tenant_id.localeCompare(b.tenant_id));
  });

const CLAIM_CODE = new RegExp(`^[A-Z0-9]{${CLAIM_CODE_LENGTH}}$`);

export const formatClaimCode = (code: string) => (code.match(/.{1,4}/g) ?? []).join("-");

export const claimServer = (account: MattraxAccount, input: { readonly code: string }, ip: string | null) =>
  Effect.gen(function* () {
    if (!account.emailVerified) {
      return yield* new Forbidden({ code: "email_unverified", message: "Verify your email address before claiming a server." });
    }
    const limiter = yield* BurstLimit;
    const allowed = (yield* limiter.allow(`claim:${account.id}`)) && (ip === null || (yield* limiter.allow(`claim-ip:${ip}`)));
    if (!allowed) return yield* tooManyRequests("Too many claim attempts. Try again in a minute.");
    const code = normaliseCode(input.code);
    if (!CLAIM_CODE.test(code)) return yield* invalidRequest("A claim code is twelve letters and digits, like ABCD-EFGH-JKLM.");
    const store = yield* TenantStore;
    const claimed = yield* store.claim(formatClaimCode(code), account.id, yield* nowSeconds);
    if (!claimed) {
      return yield* new Forbidden({
        code: "claim_invalid",
        message: "That claim code is wrong, expired or already used. Restart the server or wait for its next connection to log a new claim link.",
      });
    }
    return { server_key: claimed.key_id, origin: claimed.origin };
  });

export const claimUrl = (code: string) => Effect.map(ServicesConfig, (config) => `${config.publicUrl}/services/claim?code=${code}`);
