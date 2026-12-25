import { Effect } from "effect";
import { describe, expect, it } from "vite-plus/test";
import { APNS_SIGNS_PER_DAY, handleServerRequest } from "./server-messages";
import type { MessageResult } from "./server-messages";
import { migratedDatabase, testServices } from "./test-d1";

const KEY = `sha256:${"b".repeat(64)}`;
const HOSTED = `sha256:${"c".repeat(64)}`;
const TENANT = "tnt_01ARZ3NDEKTSV4RRFFQ69G5FA0";

const world = (options: { readonly burst?: (key: string) => boolean } = {}) => {
  const layer = testServices(migratedDatabase(), { hostedServerKeys: [HOSTED], ...(options.burst ? { burst: options.burst } : null) });
  return (key: string, type: string, body: unknown, context: { readonly reserve?: boolean; readonly ip?: string; readonly origin?: string } = {}): Promise<MessageResult> =>
    Effect.runPromise(
      handleServerRequest(key, type, body, { reserveApns: Effect.succeed(context.reserve ?? true), ip: context.ip ?? null, origin: context.origin ?? null }).pipe(Effect.provide(layer)),
    );
};

describe("server requests", () => {
  it("answers hello with whether the key is hosted and hands back the announced origin", async () => {
    const send = world();
    const hello = { origin: "https://mdm.acme.com", version: "0.1.0" };
    expect(await send(KEY, "hello", hello)).toEqual({ reply: { ok: { hosted: false } }, origin: "https://mdm.acme.com" });
    expect(await send(HOSTED, "hello", hello)).toEqual({ reply: { ok: { hosted: true } }, origin: "https://mdm.acme.com" });
    expect(await send(KEY, "hello", { origin: "https://mdm.acme.com/path", version: "0.1.0" })).toMatchObject({ reply: { error: { code: "invalid_request" } } });
  });

  it("gives a self-hosted server's tenants no flags without asking Stripe", async () => {
    const send = world();
    expect((await send(KEY, "usage", { tenant_id: TENANT, active_devices: 500 })).reply).toEqual({ ok: {} });
    expect((await send(KEY, "usage", { tenant_id: TENANT })).reply).toMatchObject({ error: { code: "invalid_request" } });
  });

  it("refuses malformed bodies, a signed_in before hello or with a bad token, and unknown types", async () => {
    const send = world();
    expect((await send(KEY, "signed_in", { id_token: "" })).reply).toMatchObject({ error: { code: "invalid_request" } });
    expect((await send(KEY, "signed_in", { id_token: "a.b.c" })).reply).toMatchObject({ error: { code: "invalid_token" } });
    expect((await send(KEY, "signed_in", { id_token: "a.b.c" }, { origin: "https://mdm.acme.com" })).reply).toMatchObject({ error: { code: "invalid_token" } });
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
});
