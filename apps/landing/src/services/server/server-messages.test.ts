import { Effect } from "effect";
import { describe, expect, it } from "vite-plus/test";
import { APNS_SIGNS_PER_DAY, apnsQuota, apnsQuotaKey, handleServerRequest } from "./server-messages";
import type { MessageResult } from "./server-messages";
import { migratedDatabase, testServices } from "../testing/test-d1";

const KEY = `sha256:${"b".repeat(64)}`;
const HOSTED = `sha256:${"c".repeat(64)}`;
const TENANT = "tnt_01ARZ3NDEKTSV4RRFFQ69G5FA0";

const world = (options: { readonly burst?: (key: string) => boolean } = {}) => {
  const layer = testServices(migratedDatabase(), { hostedServerKeys: [HOSTED], ...(options.burst ? { burst: options.burst } : null) });
  return (key: string, type: string, body: unknown, context: { readonly reserve?: boolean; readonly ip?: string } = {}): Promise<MessageResult> =>
    Effect.runPromise(
      handleServerRequest(key, type, body, {
        reserveApns: Effect.succeed(context.reserve ?? true),
        clientSecret: Effect.succeed(`secret-for-${key}`),
        ip: context.ip ?? null,
      }).pipe(Effect.provide(layer)),
    );
};

describe("server requests", () => {
  it("answers hello with whether the key is hosted and its client secret, and hands back the announced origin", async () => {
    const send = world();
    const hello = { origin: "https://mdm.acme.com", version: "0.1.0" };
    expect(await send(KEY, "hello", hello)).toEqual({ reply: { ok: { hosted: false, client_secret: `secret-for-${KEY}` } }, origin: "https://mdm.acme.com" });
    expect(await send(HOSTED, "hello", hello)).toEqual({ reply: { ok: { hosted: true, client_secret: `secret-for-${HOSTED}` } }, origin: "https://mdm.acme.com" });
    expect(await send(KEY, "hello", { origin: "https://mdm.acme.com/path", version: "0.1.0" })).toMatchObject({ reply: { error: { code: "invalid_request" } } });
  });

  it("gives a self-hosted server's tenants no allowance without asking Stripe", async () => {
    const send = world();
    expect((await send(KEY, "usage", { tenant_id: TENANT, active_devices: 500 })).reply).toEqual({ ok: {} });
    expect((await send(KEY, "usage", { tenant_id: TENANT })).reply).toMatchObject({ error: { code: "invalid_request" } });
  });

  it("refuses malformed bodies and unknown types", async () => {
    const send = world();
    expect((await send(KEY, "signed_in", { id_token: "a.b.c" })).reply).toMatchObject({ error: { code: "unknown_type" } });
    expect((await send(KEY, "purged", { tenant_id: "contoso" })).reply).toMatchObject({ error: { code: "invalid_request" } });
    expect((await send(KEY, "tenants", { tenants: [] })).reply).toMatchObject({ error: { code: "unknown_type" } });
  });

  it("refuses APNs signing past the day's allowance, past the IP's burst and with malformed bodies", async () => {
    const send = world({ burst: (key) => key !== "apns-sign-ip:198.51.100.9" });
    const body = { tenant_id: TENANT, csr: "MIIBfake" };
    expect((await send(KEY, "apns_sign", body, { reserve: false })).reply).toEqual({ error: { code: "rate_limited", message: "Too many APNs signings today" } });
    expect((await send(KEY, "apns_sign", body, { ip: "198.51.100.9" })).reply).toMatchObject({ error: { code: "rate_limited" } });
    expect((await send(KEY, "apns_sign", { tenant_id: "contoso", csr: "MIIB" })).reply).toMatchObject({ error: { code: "invalid_request" } });
    expect(APNS_SIGNS_PER_DAY).toBe(20);
  });

  it("allows only the daily APNs signing quota and keys it by UTC day", () => {
    const now = Date.UTC(2026, 0, 2, 12, 0, 0);
    expect(apnsQuotaKey(now)).toBe("apns:2026-01-02");
    expect(apnsQuota(APNS_SIGNS_PER_DAY - 1, now)).toEqual({
      key: "apns:2026-01-02",
      allowed: true,
      nextUsed: APNS_SIGNS_PER_DAY,
    });
    expect(apnsQuota(APNS_SIGNS_PER_DAY, now)).toEqual({
      key: "apns:2026-01-02",
      allowed: false,
      nextUsed: APNS_SIGNS_PER_DAY + 1,
    });
  });
});
