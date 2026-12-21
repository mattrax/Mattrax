import { beforeEach, describe, expect, it } from "vite-plus/test";
import { bytesToBase64 } from "./apple";
import { authorizationHeader, canonicalRequest, keyFingerprint, sha256HexBytes } from "./signing";
import { renderTemplate } from "./templates";
import { DAY, harness, platformKey, WEBHOOK_SECRET } from "./test-support";
import type { Harness, RequestOptions } from "./test-support";

const V1 = "/services/api/v1";
const MINUTE = 60;

let api: Harness;
beforeEach(() => {
  api = harness();
});

interface Key {
  readonly privateKey: CryptoKey;
  readonly raw: Uint8Array<ArrayBuffer>;
  readonly base64: string;
  readonly fingerprint: string;
}

async function newKey(): Promise<Key> {
  const pair = (await crypto.subtle.generateKey({ name: "ML-DSA-65" }, true, ["sign", "verify"])) as CryptoKeyPair;
  const raw = new Uint8Array(await crypto.subtle.exportKey("raw-public" as "raw", pair.publicKey));
  return { privateKey: pair.privateKey, raw, base64: bytesToBase64(raw), fingerprint: await keyFingerprint(raw) };
}

interface SignOptions {
  keyId?: string;
  timestamp?: number;
  requestId?: string;
  /** Send this X-Mattrax-Server-Version header value, or omit it when absent. */
  serverVersion?: string;
}

const sha256 = (text: string) => sha256HexBytes(new TextEncoder().encode(text));

async function signed(method: string, path: string, body: unknown, key: Key, options: SignOptions = {}) {
  const text = body === undefined ? "" : JSON.stringify(body);
  const timestamp = String(options.timestamp ?? api.now());
  const requestId = options.requestId ?? `req_${crypto.randomUUID()}`;
  const keyId = options.keyId ?? key.fingerprint;
  const canonical = canonicalRequest({
    method,
    target: path,
    timestamp,
    requestId,
    bodySha256: await sha256(text),
    keyId,
  });
  const signature = new Uint8Array(await crypto.subtle.sign({ name: "ML-DSA-65" }, key.privateKey, new TextEncoder().encode(canonical)));
  const headers: Record<string, string> = {
    "x-mattrax-key-id": keyId,
    "x-mattrax-request-id": requestId,
    "x-mattrax-timestamp": timestamp,
    authorization: authorizationHeader(signature),
  };
  if (options.serverVersion !== undefined) headers["x-mattrax-server-version"] = options.serverVersion;
  const request: RequestOptions = { raw: body === undefined ? undefined : text, origin: null, headers };
  return api.request(method, path, undefined, request);
}

const platformSigningKey: Key = {
  privateKey: platformKey.privateKey,
  raw: platformKey.raw,
  base64: platformKey.base64,
  fingerprint: await keyFingerprint(platformKey.raw),
};

const platform = (method: string, path: string, body?: unknown, options: SignOptions = {}) =>
  signed(method, path, body, platformSigningKey, { keyId: platformKey.keyId, ...options });

const linkBody = (key: Key, overrides: Record<string, string> = {}) => ({
  public_key: key.base64,
  local_tenant_id: "tnt_cloud",
  tenant_name: "Cloud Co",
  server_origin: "https://cloud.acme.test",
  server_version: "2.0.0",
  ...overrides,
});

async function createHosted(key?: Key) {
  const linkKey = key ?? (await newKey());
  const response = await platform("POST", `${V1}/internal/cloud/tenants`, linkBody(linkKey));
  return { response, key: linkKey, linkId: response.body?.link_id as string };
}

const asTenant = (link: { key: Key; linkId: string }, method = "GET", path = "/tenants/me", body?: unknown, options: SignOptions = {}) =>
  signed(method, `${V1}${path}`, body, link.key, { keyId: link.linkId, ...options });

type LinkRow = Record<string, null | number | bigint | string | NodeJS.NonSharedUint8Array>;

const linkRow = (id: string) => api.sql.prepare("SELECT * FROM tenant_links WHERE id = ?").get(id) as LinkRow;
const auditCount = (event: string, linkId?: string) =>
  (
    api.sql
      .prepare(`SELECT count(*) AS n FROM audit_events WHERE event = ? ${linkId ? "AND tenant_link_id = ?" : ""}`)
      .get(...((linkId ? [event, linkId] : [event]) as never[])) as { n: number }
  ).n;

const latestSession = () => [...api.stripe.sessions.values()].at(-1)!;

async function webhook(type: string, id: string) {
  const payload = JSON.stringify({ id: "evt_1", type, data: { object: { id, status: "active" } } });
  const timestamp = api.now();
  const key = await crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(WEBHOOK_SECRET),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const mac = new Uint8Array(await crypto.subtle.sign("HMAC", key, new TextEncoder().encode(`${timestamp}.${payload}`)));
  const hex = Array.from(mac, (byte) => byte.toString(16).padStart(2, "0")).join("");
  return api.request("POST", `${V1}/stripe/webhook`, undefined, {
    raw: payload,
    origin: null,
    headers: { "stripe-signature": `t=${timestamp},v1=${hex}` },
  });
}

async function startHostedBilling(link: { key: Key; linkId: string }) {
  const response = await platform("POST", `${V1}/internal/cloud/tenants/${link.linkId}/checkout`);
  expect(response.status).toBe(200);
  const session = latestSession();
  return { response, session };
}

async function hostedWithSubscription() {
  const link = await createHosted();
  const { session } = await startHostedBilling(link);
  const subscription = api.stripe.complete(session.id);
  expect((await webhook("checkout.session.completed", session.id)).status).toBe(200);
  return { ...link, session, subscription };
}

describe("platform authentication", () => {
  it("authenticates configured platform keys and rejects wrong keys and wrong scopes", async () => {
    const createdKey = await newKey();
    const created = await platform("POST", `${V1}/internal/cloud/tenants`, linkBody(createdKey));
    expect(created.status).toBe(200);
    expect(created.body).toEqual({ link_id: expect.stringMatching(/^tl_/) });

    const path = `${V1}/internal/cloud/tenants`;
    const wrongSignature = await signed("POST", path, linkBody(await newKey()), await newKey(), {
      keyId: platformKey.keyId,
    });
    expect([wrongSignature.status, wrongSignature.body.code]).toEqual([401, "signature_invalid"]);

    const unconfigured = await signed("POST", path, linkBody(await newKey()), platformSigningKey, {
      keyId: "platform:2",
    });
    expect([unconfigured.status, unconfigured.body.code]).toEqual([403, "forbidden"]);

    const newKeyOnCloud = await signed("POST", path, linkBody(await newKey()), await newKey());
    expect([newKeyOnCloud.status, newKeyOnCloud.body.code]).toEqual([403, "forbidden"]);

    const tenantKeyOnCloud = await signed("POST", path, linkBody(await newKey()), createdKey, {
      keyId: created.body.link_id,
    });
    expect([tenantKeyOnCloud.status, tenantKeyOnCloud.body.code]).toEqual([403, "forbidden"]);

    // Platform keys cannot call the tenant endpoints either.
    const platformOnTenant = await platform("GET", `${V1}/tenants/me`);
    expect([platformOnTenant.status, platformOnTenant.body.code]).toEqual([403, "forbidden"]);
  });

  it("only looks up hosted links on Cloud routes", async () => {
    const selfKey = await newKey();
    const self = await signed("POST", `${V1}/tenant-links`, linkBody(selfKey), selfKey);
    expect(self.status).toBe(200);
    const checkout = await platform("POST", `${V1}/internal/cloud/tenants/${self.body.link_id}/checkout`);
    expect([checkout.status, checkout.body.code]).toEqual([404, "link_not_found"]);
    const usage = await platform("PUT", `${V1}/internal/cloud/tenants/${self.body.link_id}/usage`, {
      period_start: api.now(),
      active_devices: 1,
    });
    expect([usage.status, usage.body.code]).toEqual([404, "link_not_found"]);
  });
});

describe("hosted links", () => {
  it("creates an active hosted link idempotently by public key", async () => {
    const key = await newKey();
    const first = await createHosted(key);
    expect(first.response.status).toBe(200);
    expect(first.response.body).toEqual({ link_id: expect.stringMatching(/^tl_[A-Za-z0-9_-]{16,64}$/) });
    expect(first.response.headers.get("mattrax-billing-status")).toBe("free");
    expect(linkRow(first.linkId)).toMatchObject({
      kind: "hosted",
      status: "active",
      account_id: null,
      stripe_customer_id: null,
      local_tenant_id: "tnt_cloud",
      tenant_name: "Cloud Co",
      server_origin: "https://cloud.acme.test",
      server_version: "2.0.0",
      expires_at: null,
      user_code_hash: null,
      checkout_session_id: null,
      stripe_subscription_id: null,
      created_ip_prefix: "platform",
    });

    const again = await createHosted(key);
    expect(again.response.status).toBe(200);
    expect(again.linkId).toBe(first.linkId);
    expect((api.sql.prepare("SELECT count(*) AS n FROM tenant_links WHERE kind = 'hosted'").get() as { n: number }).n).toBe(1);
    expect(auditCount("link_created", first.linkId)).toBe(1);
  });

  it("rejects a key in use, including a self-hosted link's key, and invalid fields", async () => {
    const selfKey = await newKey();
    const self = await signed("POST", `${V1}/tenant-links`, linkBody(selfKey), selfKey);
    expect(self.status).toBe(200);
    const inUse = await platform("POST", `${V1}/internal/cloud/tenants`, linkBody(selfKey));
    expect([inUse.status, inUse.body.code]).toEqual([409, "public_key_in_use"]);

    for (const body of [
      linkBody(await newKey(), { public_key: "not-base64" }),
      linkBody(await newKey(), { public_key: bytesToBase64(new Uint8Array([1, 2, 3])) }),
      linkBody(await newKey(), { tenant_name: "" }),
      linkBody(await newKey(), { server_origin: "https://cloud.acme.test/path" }),
      linkBody(await newKey(), { local_tenant_id: "bad id" }),
    ]) {
      const bad = await platform("POST", `${V1}/internal/cloud/tenants`, body);
      expect([bad.status, bad.body.code]).toEqual([400, "invalid_request"]);
    }
  });

  it("re-keys a hosted link with platform auth, idempotently and guarded by replaces", async () => {
    const link = await createHosted();
    const next = await newKey();
    const path = `${V1}/internal/cloud/tenants/${link.linkId}/rekey`;
    const swap = await platform("POST", path, { public_key: next.base64, replaces: link.key.fingerprint });
    expect([swap.status, swap.body]).toEqual([200, { link_id: link.linkId }]);
    expect(linkRow(link.linkId).previous_public_key).not.toBeNull();
    expect(auditCount("link_rekeyed", link.linkId)).toBe(1);

    expect((await asTenant(link)).body.code).toBe("link_key_replaced");
    const moved = await asTenant({ key: next, linkId: link.linkId });
    expect(moved.status).toBe(200);
    expect(moved.body).toMatchObject({ kind: "hosted", status: "active", server_origin: "https://cloud.acme.test" });

    const retry = await platform("POST", path, { public_key: next.base64, replaces: link.key.fingerprint });
    expect([retry.status, retry.body]).toEqual([200, { link_id: link.linkId }]);
    expect(auditCount("link_rekeyed", link.linkId)).toBe(1);

    const mismatch = await platform("POST", path, { public_key: (await newKey()).base64, replaces: link.key.fingerprint });
    expect([mismatch.status, mismatch.body.code]).toEqual([409, "key_mismatch"]);

    const other = await createHosted();
    const inUse = await platform("POST", path, { public_key: other.key.base64, replaces: next.fingerprint });
    expect([inUse.status, inUse.body.code]).toEqual([409, "public_key_in_use"]);

    const revoked = await createHosted();
    expect((await asTenant(revoked, "DELETE")).status).toBe(204);
    const onRevoked = await platform("POST", `${V1}/internal/cloud/tenants/${revoked.linkId}/rekey`, {
      public_key: (await newKey()).base64,
      replaces: revoked.key.fingerprint,
    });
    expect([onRevoked.status, onRevoked.body.code]).toEqual([403, "link_revoked"]);
  });

  it("rejects a hosted re-key not signed by the platform key", async () => {
    const link = await createHosted();
    const next = await newKey();
    const response = await signed("POST", `${V1}/internal/cloud/tenants/${link.linkId}/rekey`, {
      public_key: next.base64,
      replaces: link.key.fingerprint,
    }, next);
    expect([response.status, response.body.code]).toEqual([403, "forbidden"]);
  });

  it("creates a metered Checkout session with a hosted customer, and reuses it while open", async () => {
    const link = await createHosted();
    const checkout = await platform("POST", `${V1}/internal/cloud/tenants/${link.linkId}/checkout`, undefined, {
      serverVersion: "2.1.0",
    });
    expect(checkout.status).toBe(200);
    const session = latestSession();
    expect(checkout.body).toEqual({ checkout_url: session.url });
    expect(session).toMatchObject({
      customer: expect.stringMatching(/^cus_/),
      price: "price_cloud_device",
      linkId: link.linkId,
      quantity: null,
      trialDays: null,
      expiresAt: api.now() + 50 * MINUTE,
      successUrl: "https://cloud.acme.test",
      cancelUrl: "https://cloud.acme.test",
      client_reference_id: link.linkId,
    });
    expect(linkRow(link.linkId)).toMatchObject({
      checkout_session_id: session.id,
      stripe_customer_id: session.customer,
      server_version: "2.1.0",
    });
    expect([...api.stripe.customers.values()]).toEqual([
      { email: null, idempotencyKey: `customer:${link.linkId}`, metadata: { link_id: link.linkId } },
    ]);
    expect(checkout.headers.get("mattrax-billing-status")).toBe("free");

    const again = await platform("POST", `${V1}/internal/cloud/tenants/${link.linkId}/checkout`);
    expect(again.body).toEqual({ checkout_url: session.url });
    expect(api.stripe.sessions.size).toBe(1);
    expect(api.stripe.customers.size).toBe(1);

    api.advance(50 * MINUTE + 1);
    const fresh = await platform("POST", `${V1}/internal/cloud/tenants/${link.linkId}/checkout`);
    const nextSession = latestSession();
    expect(fresh.body).toEqual({ checkout_url: nextSession.url });
    expect(nextSession.id).not.toBe(session.id);
    expect(linkRow(link.linkId).checkout_session_id).toBe(nextSession.id);
    expect(api.stripe.customers.size).toBe(1);
  });

  it("creates a Customer Portal session returning to the hosted origin", async () => {
    const link = await createHosted();
    const portal = await platform("POST", `${V1}/internal/cloud/tenants/${link.linkId}/portal`);
    expect(portal.status).toBe(200);
    const customerId = linkRow(link.linkId).stripe_customer_id as string;
    expect(customerId).toMatch(/^cus_/);
    expect(portal.body).toEqual({ url: `https://billing.stripe.test/${customerId}` });
    expect(api.stripe.portalSessions).toEqual([{ customer: customerId, returnUrl: "https://cloud.acme.test" }]);
    expect([...api.stripe.customers.values()]).toEqual([
      { email: null, idempotencyKey: `customer:${link.linkId}`, metadata: { link_id: link.linkId } },
    ]);
    expect((await platform("POST", `${V1}/internal/cloud/tenants/${link.linkId}/portal`)).body).toEqual(portal.body);
    expect(api.stripe.customers.size).toBe(1);
  });

  it("activates hosted links from checkout.session.completed and syncs subscriptions", async () => {
    const link = await createHosted();
    const { session } = await startHostedBilling(link);
    const subscription = api.stripe.complete(session.id);
    expect((await webhook("checkout.session.completed", session.id)).status).toBe(200);
    expect(linkRow(link.linkId)).toMatchObject({
      status: "active",
      checkout_session_id: null,
      stripe_subscription_id: subscription.id,
      stripe_status: "active",
    });
    expect(auditCount("link_activated", link.linkId)).toBe(0);
    expect(auditCount("subscription_started", link.linkId)).toBe(1);
    const me = await asTenant(link);
    expect(me.status).toBe(200);
    expect(me.headers.get("mattrax-billing-status")).toBe("active");

    api.stripe.setStatus(subscription.id, "past_due");
    await webhook("customer.subscription.updated", subscription.id);
    expect(linkRow(link.linkId).stripe_status).toBe("past_due");
    expect((await asTenant(link)).headers.get("mattrax-billing-status")).toBe("past_due");

    const duplicate = api.stripe.addSubscription(link.linkId, "active");
    await webhook("customer.subscription.created", duplicate.id);
    expect(api.stripe.subscriptions.get(duplicate.id)!.status).toBe("canceled");
    expect(linkRow(link.linkId).stripe_subscription_id).toBe(subscription.id);

    const orphan = api.stripe.addSubscription("tl_doesnotexist0000000000", "active");
    await webhook("customer.subscription.created", orphan.id);
    expect(api.stripe.subscriptions.get(orphan.id)!.status).toBe("canceled");

    expect((await asTenant(link, "DELETE")).status).toBe(204);
    expect(api.stripe.subscriptions.get(subscription.id)!.cancel_at_period_end).toBe(true);
    const late = api.stripe.addSubscription(link.linkId, "active");
    await webhook("customer.subscription.created", late.id);
    expect(api.stripe.subscriptions.get(late.id)!.status).toBe("canceled");
  });

  it("reports hosted usage to Stripe's meter with period validation and timestamps", async () => {
    const link = await hostedWithSubscription();
    const now = api.now();
    const start = now - 5 * DAY;
    const end = start + 30 * DAY;
    api.stripe.setPeriod(link.subscription.id, start, end);
    const customerId = linkRow(link.linkId).stripe_customer_id as string;

    const first = await platform("PUT", `${V1}/internal/cloud/tenants/${link.linkId}/usage`, {
      period_start: start,
      active_devices: 8,
    });
    expect([first.status, first.body]).toEqual([200, { period_start: start, period_end: end }]);
    expect(first.headers.get("mattrax-billing-status")).toBe("active");
    expect(api.stripe.meterEvents).toEqual([
      {
        event_name: "mattrax_cloud_active_devices",
        payload: { stripe_customer_id: customerId, value: 8 },
        identifier: `${link.linkId}:${start}:${now}`,
        timestamp: Math.min(now, end - 1),
      },
    ]);

    const earlier = start - 30 * DAY;
    api.advance(MINUTE);
    const reportNow = api.now();
    const second = await platform("PUT", `${V1}/internal/cloud/tenants/${link.linkId}/usage`, {
      period_start: earlier,
      active_devices: 3,
    });
    expect([second.status, second.body]).toEqual([200, { period_start: start, period_end: end }]);
    expect(api.stripe.meterEvents.at(-1)).toEqual({
      event_name: "mattrax_cloud_active_devices",
      payload: { stripe_customer_id: customerId, value: 3 },
      identifier: `${link.linkId}:${earlier}:${reportNow}`,
      timestamp: Math.min(reportNow, start - 1),
    });

    const finishedStart = now - 40 * DAY;
    const finishedEnd = now - 10 * DAY;
    api.stripe.setPeriod(link.subscription.id, finishedStart, finishedEnd);
    const finished = await platform("PUT", `${V1}/internal/cloud/tenants/${link.linkId}/usage`, {
      period_start: finishedStart,
      active_devices: 1,
    });
    expect([finished.status, finished.body]).toEqual([200, { period_start: finishedStart, period_end: finishedEnd }]);
    expect(api.stripe.meterEvents.at(-1)!.timestamp).toBe(finishedEnd - 1);
  });

  it("validates usage input and requires a hosted subscription", async () => {
    const link = await hostedWithSubscription();
    const start = api.now();
    api.stripe.setPeriod(link.subscription.id, start, start + 30 * DAY);
    const before = api.stripe.meterEvents.length;
    for (const body of [
      { period_start: start, active_devices: -1 },
      { period_start: start, active_devices: 1.5 },
      { period_start: start, active_devices: "2" },
      { period_start: start - 36 * DAY, active_devices: 1 },
      { period_start: start + 1, active_devices: 1 },
    ]) {
      const bad = await platform("PUT", `${V1}/internal/cloud/tenants/${link.linkId}/usage`, body);
      expect([bad.status, bad.body.code]).toEqual([400, "invalid_request"]);
    }
    expect(api.stripe.meterEvents).toHaveLength(before);

    const bare = await createHosted();
    const noSubscription = await platform("PUT", `${V1}/internal/cloud/tenants/${bare.linkId}/usage`, {
      period_start: api.now(),
      active_devices: 1,
    });
    expect([noSubscription.status, noSubscription.body.code, noSubscription.headers.get("mattrax-billing-status")]).toEqual([
      402,
      "billing_required",
      "free",
    ]);
  });
});

describe("cloud_device_limit template", () => {
  it("renders the free tier and per-device price", () => {
    const rendered = renderTemplate(
      "cloud_device_limit",
      { active_devices: 7 },
      { tenantName: "Acme", serverOrigin: "https://mdm.acme.test", hosted: true },
    );
    expect(rendered).not.toBeNull();
    expect(rendered!.subject).not.toContain("Acme");
    expect(rendered!.subject).toContain("5");
    expect(rendered!.text).toContain("Acme");
    expect(rendered!.text).toContain("7 active devices");
    expect(rendered!.text).toContain("first 5 active devices");
    expect(rendered!.text).toContain("$3 per month");
    for (const params of [{ active_devices: 0 }, { active_devices: -1 }, { active_devices: "7" }, {}]) {
      expect(
        renderTemplate("cloud_device_limit", params, { tenantName: "Acme", serverOrigin: "https://mdm.acme.test", hosted: true }),
      ).toBeNull();
    }
  });

  it("sends through the hosted tenant email endpoint", async () => {
    const link = await createHosted();
    const response = await asTenant(link, "POST", "/tenants/me/email", {
      template_id: "cloud_device_limit",
      to: "Admin@Acme.test",
      params: { active_devices: 7 },
    });
    expect(response.status).toBe(200);
    expect(api.mails.at(-1)!.to).toBe("admin@acme.test");
    expect(api.mails.at(-1)!.from).toEqual({ name: "Mattrax", address: "hello@mattrax.app" });
    expect(api.mails.at(-1)!.text).toContain("7 active devices");
    expect(api.mails.at(-1)!.text).not.toContain("self-hosted");
  });
});
