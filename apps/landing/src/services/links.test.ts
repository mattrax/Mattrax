import { readFileSync } from "node:fs";
import { beforeEach, describe, expect, it } from "vite-plus/test";
import { bytesToBase64 } from "./apple";
import { billingAllowed, billingHeader } from "./billing";
import {
  authorizationHeader,
  base64UrlToBytes,
  canonicalRequest,
  keyFingerprint,
  sha256HexBytes,
  verifyMlDsa65,
} from "./signing";
import { TENANT_CAPS } from "./tenant";
import { DAY, harness, makeCsr, vendorCertificate, WEBHOOK_SECRET } from './test-support';
import type { Harness, RequestOptions } from './test-support';
import { MailError } from "./platform";
import { Effect } from "effect";

const V1 = "/services/api/v1";
const HOUR = 60 * 60;

let api: Harness;
beforeEach(() => {
  api = harness();
});

// --- Keys and signed requests -------------------------------------------------------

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
  /** Sign this target instead of the one sent. */
  signedPath?: string;
  /** Send this body instead of the one signed. */
  sentBody?: string;
  ip?: string;
}

const sha256 = (text: string) => sha256HexBytes(new TextEncoder().encode(text));

async function signed(method: string, path: string, body: unknown, key: Key, options: SignOptions = {}) {
  const text = body === undefined ? "" : JSON.stringify(body);
  const timestamp = String(options.timestamp ?? api.now());
  const requestId = options.requestId ?? `req_${crypto.randomUUID()}`;
  const keyId = options.keyId ?? key.fingerprint;
  const canonical = canonicalRequest({
    method,
    target: options.signedPath ?? path,
    timestamp,
    requestId,
    bodySha256: await sha256(text),
    keyId,
  });
  const signature = new Uint8Array(await crypto.subtle.sign({ name: "ML-DSA-65" }, key.privateKey, new TextEncoder().encode(canonical)));
  const request: RequestOptions = {
    raw: options.sentBody ?? (body === undefined ? undefined : text),
    origin: null,
    ip: options.ip,
    headers: {
      "x-mattrax-key-id": keyId,
      "x-mattrax-request-id": requestId,
      "x-mattrax-timestamp": timestamp,
      "x-mattrax-server-version": "1.2.3",
      authorization: authorizationHeader(signature),
    },
  };
  return api.request(method, path, undefined, request);
}

const linkBody = (key: Key, overrides: Record<string, string> = {}) => ({
  public_key: key.base64,
  local_tenant_id: "tnt_acme",
  tenant_name: "Acme",
  server_origin: "https://mdm.acme.test",
  server_version: "1.2.3",
  ...overrides,
});

/** Signed by a link's key: `/tenants/me...`. */
const asTenant = (link: { key: Key; linkId: string }, method = "GET", path = "/tenants/me", body?: unknown, options: SignOptions = {}) =>
  signed(method, `${V1}${path}`, body, link.key, { keyId: link.linkId, ...options });

async function createLink(key?: Key, options: SignOptions = {}) {
  const linkKey = key ?? (await newKey());
  const response = await signed("POST", `${V1}/tenant-links`, linkBody(linkKey), linkKey, options);
  return { response, key: linkKey, linkId: response.body?.link_id as string, userCode: response.body?.user_code as string };
}

// --- Accounts -----------------------------------------------------------------------

async function signIn(email: string) {
  const start = await api.request("POST", `${V1}/auth/email/start`, { email });
  const code = /sign-in code is (\d{8})/.exec(api.mails.at(-1)!.text)![1];
  const response = await api.request("POST", `${V1}/auth/email/verify`, { login_id: start.body.login_id, code });
  expect(response.status).toBe(200);
  return { cookie: response.headers.get("set-cookie")!.split(";")[0], accountId: response.body.id as string };
}

const approve = (linkId: string, cookie: string, user_code?: string) =>
  api.request("POST", `${V1}/tenant-links/${linkId}/approve`, user_code === undefined ? {} : { user_code }, { cookie });

const latestSession = () => [...api.stripe.sessions.values()].at(-1)!;
const checkoutReturn = (sessionId: string) => api.request("GET", `/services/checkout/return?session_id=${sessionId}`, undefined, { origin: null });

/** A linked, approved and paid (trialing) tenant. */
async function activeTenant(email = "owner@example.com") {
  const link = await createLink();
  const owner = await signIn(email);
  expect((await approve(link.linkId, owner.cookie, link.userCode)).status).toBe(200);
  const session = latestSession();
  const subscription = api.stripe.complete(session.id);
  const back = await checkoutReturn(session.id);
  expect(back.status).toBe(303);
  return { ...link, ...owner, subscription };
}

type LinkRow = Record<string, null | number | bigint | string | NodeJS.NonSharedUint8Array>;

const linkRow = (id: string) =>
  api.sql.prepare("SELECT * FROM tenant_links WHERE id = ?").get(id) as LinkRow;
const auditCount = (event: string, linkId?: string) =>
  (
    api.sql
      .prepare(`SELECT count(*) AS n FROM audit_events WHERE event = ? ${linkId ? "AND tenant_link_id = ?" : ""}`)
      .get(...((linkId ? [event, linkId] : [event]) as never[])) as { n: number }
  ).n;

async function webhook(type: string, id: string, options: { timestamp?: number; secret?: string } = {}) {
  const payload = JSON.stringify({ id: "evt_1", type, data: { object: { id, status: "active" } } });
  const timestamp = options.timestamp ?? api.now();
  const key = await crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(options.secret ?? WEBHOOK_SECRET),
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

// --- Request signing ------------------------------------------------------------------

describe("request signing", () => {
  it("matches the cross-language test vectors", async () => {
    const fixture = JSON.parse(
      readFileSync(new URL("../../../../crates/services-sdk/tests/fixtures/request_signature.json", import.meta.url), "utf8"),
    );
    const publicKey = Uint8Array.from(atob(fixture.public_key), (char) => char.charCodeAt(0));
    expect(await keyFingerprint(publicKey)).toBe(fixture.fingerprint);
    for (const vector of fixture.vectors) {
      expect(await sha256(vector.body)).toBe(vector.body_sha256);
      const canonical = canonicalRequest({
        method: vector.method,
        target: vector.target,
        timestamp: vector.timestamp,
        requestId: vector.request_id,
        bodySha256: vector.body_sha256,
        keyId: vector.key_id,
      });
      expect(canonical).toBe(vector.canonical);
      expect(await verifyMlDsa65(publicKey, base64UrlToBytes(vector.signature)!, canonical)).toBe(true);
      expect(await verifyMlDsa65(publicKey, base64UrlToBytes(vector.signature)!, `${canonical} `)).toBe(false);
    }
  });

  it("rejects bad signatures, stale timestamps and changed targets or bodies", async () => {
    const key = await newKey();
    const path = `${V1}/tenant-links`;
    const cases = [
      await signed("POST", path, linkBody(key), key, { timestamp: api.now() - 301 }),
      await signed("POST", path, linkBody(key), key, { timestamp: api.now() + 301 }),
      await signed("POST", path, linkBody(key), key, { signedPath: `${path}?x=1` }),
      await signed("POST", path, linkBody(key), key, { sentBody: JSON.stringify(linkBody(key, { tenant_name: "Evil" })) }),
      // The key ID must be the fingerprint of the key in the body.
      await signed("POST", path, linkBody(key), key, { keyId: (await newKey()).fingerprint }),
      await api.request("POST", path, linkBody(key), { origin: null }),
    ];
    expect(cases.map((response): [number, unknown] => [response.status, response.body.code])).toEqual(
      Array.from({ length: 6 }, (): [number, string] => [401, "signature_invalid"]),
    );
    // Within the window, it is accepted.
    expect((await signed("POST", path, linkBody(key), key, { timestamp: api.now() - 299 })).status).toBe(200);
  });

  it("scopes key IDs to their endpoints", async () => {
    const link = await activeTenant();
    const asLinkKey = await signed("POST", `${V1}/tenant-links`, linkBody(link.key), link.key, { keyId: link.linkId });
    expect([asLinkKey.status, asLinkKey.body.code]).toEqual([403, "forbidden"]);
    const asNewKey = await signed("GET", `${V1}/tenants/me`, undefined, link.key);
    expect([asNewKey.status, asNewKey.body.code]).toEqual([403, "forbidden"]);
    const otherKey = await asTenant({ key: await newKey(), linkId: link.linkId });
    expect([otherKey.status, otherKey.body.code]).toEqual([401, "signature_invalid"]);
  });

  it("only lets a pending link learn that it is not active", async () => {
    const link = await createLink();
    for (const [method, path, body] of [
      ["GET", "/tenants/me", undefined],
      ["POST", "/tenants/me/email", { template_id: "login_code", to: "a@example.com", params: { code: "123456" } }],
      ["DELETE", "/tenants/me", undefined],
    ] as const) {
      const response = await asTenant(link, method, path, body);
      expect([response.status, response.body.code]).toEqual([403, "link_not_active"]);
      expect(response.headers.get("mattrax-billing-status")).toBe("none");
    }
  });
});

// --- Linking --------------------------------------------------------------------------

describe("linking a self-hosted tenant", () => {
  it("creates a pending link, approves it with the user code and activates it through Checkout", async () => {
    const link = await createLink();
    expect(link.response.status).toBe(200);
    expect(link.response.body).toEqual({
      link_id: expect.stringMatching(/^tl_[A-Za-z0-9_-]{22}$/),
      authorize_url: `https://mattrax.test/services/authorize/${link.linkId}`,
      user_code: expect.stringMatching(/^[0-9A-HJKMNP-TV-Z]{4}-[0-9A-HJKMNP-TV-Z]{4}$/),
      expires_at: api.now() + HOUR,
    });
    expect(JSON.stringify(linkRow(link.linkId))).not.toContain(link.userCode);

    const summary = await api.request("GET", `${V1}/tenant-links/${link.linkId}/summary`);
    expect(summary.body).toEqual({
      link_id: link.linkId,
      tenant_name: "Acme",
      server_origin: "https://mdm.acme.test",
      fingerprint: link.key.fingerprint,
      expires_at: api.now() + HOUR,
      approved: false,
    });

    const owner = await signIn("owner@example.com");
    api.advance(10 * 60);
    const approved = await approve(link.linkId, owner.cookie, link.userCode.toLowerCase());
    expect(approved.status).toBe(200);
    const session = latestSession();
    expect(approved.body.checkout_url).toBe(session.url);
    expect(session).toMatchObject({
      price: "price_self_hosted",
      linkId: link.linkId,
      client_reference_id: link.linkId,
      trialDays: 30,
      expiresAt: api.now() + 50 * 60,
      successUrl: "https://mattrax.test/services/checkout/return?session_id={CHECKOUT_SESSION_ID}",
    });
    expect([...api.stripe.customers.values()]).toEqual([{ email: "owner@example.com", idempotencyKey: `customer:${owner.accountId}` }]);

    // Coming back to the authorize page reuses the session, without the code.
    expect((await approve(link.linkId, owner.cookie)).body.checkout_url).toBe(session.url);
    expect(api.stripe.sessions.size).toBe(1);
    expect((await asTenant(link)).body.code).toBe("link_not_active");

    api.stripe.complete(session.id);
    const back = await checkoutReturn(session.id);
    expect([back.status, back.headers.get("location")]).toEqual([303, `/services/account/tenants/${link.linkId}`]);
    // The webhook arriving afterwards changes nothing.
    expect((await webhook("checkout.session.completed", session.id)).status).toBe(200);
    expect(auditCount("link_activated", link.linkId)).toBe(1);

    const me = await asTenant(link);
    expect(me.status).toBe(200);
    expect(me.body).toEqual({
      link_id: link.linkId,
      kind: "self_hosted",
      status: "active",
      tenant_name: "Acme",
      server_origin: "https://mdm.acme.test",
      local_tenant_id: "tnt_acme",
    });
    expect(me.headers.get("mattrax-billing-status")).toBe("trialing");
    expect(linkRow(link.linkId)).toMatchObject({ server_version: "1.2.3", checkout_session_id: null, stripe_status: "trialing" });
    expect((await api.request("GET", `${V1}/tenant-links/${link.linkId}/summary`)).status).toBe(404);
  });

  it("is idempotent by public key", async () => {
    const first = await createLink();
    const again = await createLink(first.key);
    expect(again.linkId).toBe(first.linkId);
    expect(again.userCode).not.toBe(first.userCode);
    const owner = await signIn("owner@example.com");
    expect((await approve(first.linkId, owner.cookie, first.userCode)).body.code).toBe("code_invalid");
    expect((await approve(first.linkId, owner.cookie, again.userCode)).status).toBe(200);
    expect((await createLink(first.key)).response.body).toEqual({
      link_id: first.linkId,
      authorize_url: null,
      user_code: null,
      expires_at: api.now() + HOUR,
    });
  });

  it("expires a link after 5 wrong codes, and keeps other accounts out once approved", async () => {
    const link = await createLink();
    const owner = await signIn("owner@example.com");
    const wrong = link.userCode.startsWith("0") ? "1111-1111" : "0000-0000";
    for (let i = 0; i < 5; i++) expect((await approve(link.linkId, owner.cookie, wrong)).body.code).toBe("code_invalid");
    expect((await approve(link.linkId, owner.cookie, link.userCode)).body.code).toBe("link_not_found");
    expect((await asTenant(link)).body.code).toBe("link_not_found");

    const next = await createLink();
    expect((await approve(next.linkId, owner.cookie, next.userCode)).status).toBe(200);
    const stranger = await signIn("stranger@example.com");
    expect((await approve(next.linkId, stranger.cookie, next.userCode)).body.code).toBe("forbidden");
    const deny = await api.request("POST", `${V1}/tenant-links/${next.linkId}/deny`, {}, { cookie: stranger.cookie });
    expect(deny.body.code).toBe("forbidden");
    expect(linkRow(next.linkId).user_code_attempts).toBe(0);
  });

  it("needs a session and our Origin to approve", async () => {
    const link = await createLink();
    const owner = await signIn("owner@example.com");
    expect((await api.request("POST", `${V1}/tenant-links/${link.linkId}/approve`, { user_code: link.userCode })).status).toBe(401);
    const crossSite = await api.request(
      "POST",
      `${V1}/tenant-links/${link.linkId}/approve`,
      { user_code: link.userCode },
      { cookie: owner.cookie, origin: "https://evil.test" },
    );
    expect(crossSite.body.code).toBe("forbidden");
  });

  it("denies a link with its user code", async () => {
    const link = await createLink();
    const owner = await signIn("owner@example.com");
    const deny = await api.request("POST", `${V1}/tenant-links/${link.linkId}/deny`, { user_code: link.userCode }, { cookie: owner.cookie });
    expect(deny.status).toBe(204);
    expect((await asTenant(link)).body.code).toBe("link_not_found");
  });

  it("activates an expired link whose Checkout session completed", async () => {
    const link = await createLink();
    const owner = await signIn("owner@example.com");
    await approve(link.linkId, owner.cookie, link.userCode);
    api.stripe.complete(latestSession().id);
    api.advance(2 * HOUR);
    const me = await asTenant(link);
    expect([me.status, me.headers.get("mattrax-billing-status")]).toEqual([200, "trialing"]);

    const abandoned = await createLink();
    await approve(abandoned.linkId, owner.cookie, abandoned.userCode);
    api.advance(2 * HOUR);
    expect((await asTenant(abandoned)).body.code).toBe("link_not_found");
  });

  it("refuses a key that another link holds", async () => {
    const link = await activeTenant();
    expect((await asTenant(link, "DELETE")).status).toBe(204);
    const again = await createLink(link.key);
    expect([again.response.status, again.response.body.code]).toEqual([409, "public_key_in_use"]);
  });

  it("limits pending links per network and in total", async () => {
    for (let i = 0; i < 20; i++) expect((await createLink(undefined, { ip: "198.51.100.7" })).response.status).toBe(200);
    const capped = await createLink(undefined, { ip: "198.51.100.9" });
    expect([capped.response.status, capped.response.body.code]).toEqual([429, "rate_limited"]);
    expect(Number(capped.response.headers.get("retry-after"))).toBe(DAY);
    expect((await createLink(undefined, { ip: "198.51.101.1" })).response.status).toBe(200);

    const insert = api.sql.prepare(
      `INSERT INTO tenant_links (id, kind, local_tenant_id, tenant_name, server_origin, public_key, status, created_ip_prefix, created_at)
       VALUES (?, 'self_hosted', 't', 'n', 'https://x.test', ?, 'pending', ?, ?)`,
    );
    for (let i = 0; i < 2000 - 21; i++) insert.run(`tl_seed${i}`, crypto.getRandomValues(new Uint8Array(8)), `10.${i % 250}.0.0/24`, api.now());
    expect((await createLink(undefined, { ip: "203.0.113.5" })).response.status).toBe(429);
  });

  it("absorbs bursts per IP", async () => {
    api.burstAllowed.value = false;
    expect((await createLink()).response.status).toBe(429);
  });
});

// --- Stripe ---------------------------------------------------------------------------

describe("Stripe webhook", () => {
  it("rejects events without a valid recent signature", async () => {
    const link = await createLink();
    const owner = await signIn("owner@example.com");
    await approve(link.linkId, owner.cookie, link.userCode);
    const session = latestSession();
    api.stripe.complete(session.id);
    expect((await webhook("checkout.session.completed", session.id, { secret: "whsec_wrong" })).status).toBe(400);
    expect((await webhook("checkout.session.completed", session.id, { timestamp: api.now() - 301 })).status).toBe(400);
    expect(linkRow(link.linkId).status).toBe("pending");
    expect((await webhook("checkout.session.completed", session.id)).status).toBe(200);
    expect(linkRow(link.linkId).status).toBe("active");
  });

  it("stores the status Stripe reports, not the one in the event", async () => {
    const link = await activeTenant();
    api.stripe.setStatus(link.subscription.id, "unpaid");
    // The event body claims "active".
    expect((await webhook("customer.subscription.updated", link.subscription.id)).status).toBe(200);
    expect(linkRow(link.linkId).stripe_status).toBe("unpaid");
  });

  it("cancels duplicate, orphaned and revoked-link subscriptions", async () => {
    const link = await activeTenant();
    const duplicate = api.stripe.addSubscription(link.linkId, "active");
    await webhook("customer.subscription.created", duplicate.id);
    expect(api.stripe.subscriptions.get(duplicate.id)!.status).toBe("canceled");
    expect(linkRow(link.linkId).stripe_subscription_id).toBe(link.subscription.id);

    const orphan = api.stripe.addSubscription("tl_doesnotexist0000000000", "active");
    await webhook("customer.subscription.created", orphan.id);
    expect(api.stripe.subscriptions.get(orphan.id)!.status).toBe("canceled");

    await asTenant(link, "DELETE");
    expect(api.stripe.subscriptions.get(link.subscription.id)!.cancel_at_period_end).toBe(true);
    const late = api.stripe.addSubscription(link.linkId, "active");
    await webhook("customer.subscription.created", late.id);
    expect(api.stripe.subscriptions.get(late.id)!.status).toBe("canceled");
  });

  it("answers 503 when Stripe is down, so Stripe retries", async () => {
    const link = await activeTenant();
    api.stripe.down.value = true;
    expect((await webhook("customer.subscription.updated", link.subscription.id)).status).toBe(503);
  });
});

describe("billing", () => {
  it.each([
    ["self_hosted", null, false, "none"],
    ["self_hosted", "trialing", true, "trialing"],
    ["self_hosted", "active", true, "active"],
    ["self_hosted", "past_due", true, "past_due"],
    ["self_hosted", "unpaid", false, "unpaid"],
    ["self_hosted", "canceled", false, "canceled"],
    ["self_hosted", "incomplete", false, "incomplete"],
    ["self_hosted", "paused", false, "paused"],
    ["self_hosted", "something_new", false, "something_new"],
    ["hosted", null, true, "free"],
    ["hosted", "active", true, "active"],
    ["hosted", "past_due", true, "past_due"],
    ["hosted", "unpaid", true, "free"],
    ["hosted", "canceled", true, "free"],
  ] as const)("%s with %s: allowed %s, header %s", (kind, stripeStatus, allowed, header) => {
    expect(billingAllowed({ kind, stripeStatus })).toBe(allowed);
    expect(billingHeader({ kind, stripeStatus })).toBe(header);
  });

  const email = (link: { key: Key; linkId: string }, template = "apns_certificate_expiring", to = "admin@acme.test") =>
    asTenant(link, "POST", "/tenants/me/email", {
      template_id: template,
      to,
      params: template === "login_code" ? { code: "123456" } : { expires_at: api.now() + 30 * DAY },
    });

  it("refuses unpaid tenants but always answers GET /tenants/me and sends login codes", async () => {
    const link = await activeTenant();
    api.stripe.setStatus(link.subscription.id, "unpaid");
    await webhook("customer.subscription.updated", link.subscription.id);

    const refused = await email(link);
    expect([refused.status, refused.body.code, refused.headers.get("mattrax-billing-status")]).toEqual([402, "billing_required", "unpaid"]);
    const me = await asTenant(link);
    expect([me.status, me.headers.get("mattrax-billing-status")]).toEqual([200, "unpaid"]);
    expect((await email(link, "login_code")).status).toBe(200);
  });

  it("checks Stripe again before refusing, at most once a minute", async () => {
    const link = await activeTenant();
    // A stale cache: Stripe says trialing.
    api.sql.prepare("UPDATE tenant_links SET stripe_status = 'canceled' WHERE id = ?").run(link.linkId);
    const fresh = await email(link);
    expect([fresh.status, fresh.headers.get("mattrax-billing-status")]).toEqual([200, "trialing"]);

    api.advance(61);
    api.stripe.setStatus(link.subscription.id, "unpaid");
    api.sql.prepare("UPDATE tenant_links SET stripe_status = 'unpaid' WHERE id = ?").run(link.linkId);
    const fetches = () => api.stripe.calls.filter((call) => call === `getSubscription ${link.subscription.id}`).length;
    const before = fetches();
    expect((await email(link)).status).toBe(402);
    api.stripe.setStatus(link.subscription.id, "active");
    expect((await email(link)).status).toBe(402);
    expect(fetches()).toBe(before + 1);
    api.advance(61);
    expect((await email(link)).status).toBe(200);
  });
});

// --- Tenant writes ----------------------------------------------------------------------

async function goLive() {
  await api.cron();
  const token = /#token=([A-Za-z0-9_-]+)/.exec(api.mails.findLast((mail) => mail.text.includes("#token="))!.text)![1];
  const certificate = await vendorCertificate(api.now());
  const response = await api.request("POST", "/services/vendor/certificate", { token, certificate: bytesToBase64(certificate) });
  expect(response.status).toBe(200);
}

describe("APNs signing", () => {
  it("signs once per request ID, and replays re-sign without counting", async () => {
    await goLive();
    const link = await activeTenant();
    const csr = bytesToBase64(await makeCsr());
    const first = await asTenant(link, "POST", "/tenants/me/apns/sign", { csr_der: csr }, { requestId: "outbox_1" });
    expect(first.status).toBe(200);
    expect(atob(first.body.plist)).toContain("<plist");
    api.advance(60);
    const replay = await asTenant(link, "POST", "/tenants/me/apns/sign", { csr_der: csr }, { requestId: "outbox_1" });
    expect(replay.body).toEqual(first.body);
    expect(auditCount("apns_signed", link.linkId)).toBe(1);
    expect(api.sql.prepare("SELECT state, outcome FROM audit_events WHERE request_id = 'outbox_1'").get()).toEqual({
      state: "done",
      outcome: await sha256(first.body.plist),
    });

    const reused = await asTenant(link, "POST", "/tenants/me/apns/sign", { csr_der: bytesToBase64(await makeCsr()) }, { requestId: "outbox_1" });
    expect([reused.status, reused.body.code]).toEqual([409, "request_id_reused"]);
  });

  it("answers in-progress reservations and takes over stale ones", async () => {
    await goLive();
    const link = await activeTenant();
    const body = { csr_der: bytesToBase64(await makeCsr()) };
    const reserve = api.sql.prepare(
      `INSERT INTO audit_events (id, occurred_at, tenant_link_id, actor, event, state, reserved_at, request_id, body_sha256)
       VALUES (?, ?, ?, 'server', 'apns_signed', 'pending', ?, ?, ?)`,
    );
    reserve.run("ae_busy", api.now(), link.linkId, api.now() - 30, "outbox_busy", await sha256(JSON.stringify(body)));
    const busy = await asTenant(link, "POST", "/tenants/me/apns/sign", body, { requestId: "outbox_busy" });
    expect([busy.status, busy.body.code, busy.headers.get("retry-after")]).toEqual([409, "request_in_progress", "90"]);

    reserve.run("ae_stale", api.now(), link.linkId, api.now() - 180, "outbox_stale", await sha256(JSON.stringify(body)));
    const stale = await asTenant(link, "POST", "/tenants/me/apns/sign", body, { requestId: "outbox_stale" });
    expect(stale.status).toBe(200);
    expect(api.sql.prepare("SELECT state FROM audit_events WHERE id = 'ae_stale'").get()).toEqual({ state: "done" });
  });

  it("allows 10 a day per tenant and releases failed reservations", async () => {
    await goLive();
    const link = await activeTenant();
    const bad = await asTenant(link, "POST", "/tenants/me/apns/sign", { csr_der: bytesToBase64(new Uint8Array([1, 2, 3])) });
    expect(bad.body.code).toBe("invalid_request");
    expect(auditCount("apns_signed", link.linkId)).toBe(0);

    const seed = api.sql.prepare(
      "INSERT INTO audit_events (id, occurred_at, tenant_link_id, actor, event) VALUES (?, ?, ?, 'server', 'apns_signed')",
    );
    for (let i = 0; i < TENANT_CAPS.apnsSignatures; i++) seed.run(`ae_${i}`, api.now() - 60, link.linkId);
    const capped = await asTenant(link, "POST", "/tenants/me/apns/sign", { csr_der: bytesToBase64(await makeCsr()) });
    expect([capped.status, capped.body.code, capped.headers.get("retry-after")]).toEqual([429, "rate_limited", String(DAY - 60)]);
  });
});

describe("tenant email", () => {
  const send = (link: { key: Key; linkId: string }, template_id: string, to: string, params: unknown, requestId?: string) =>
    asTenant(link, "POST", "/tenants/me/email", { template_id, to, params }, { requestId });
  const seed = (linkId: string, event: string, recipient: string, count: number) => {
    const insert = api.sql.prepare(
      "INSERT INTO audit_events (id, occurred_at, tenant_link_id, actor, event, recipient) VALUES (?, ?, ?, 'server', ?, ?)",
    );
    for (let i = 0; i < count; i++) insert.run(`ae_${crypto.randomUUID()}`, api.now(), linkId, event, recipient);
  };

  it("renders the template with the tenant name only in the body", async () => {
    const link = await activeTenant();
    const response = await send(link, "login_code", "Admin@Acme.test", { code: "4821-7730" });
    expect(response.status).toBe(200);
    expect(response.body.message_id).toMatch(/^msg_/);
    const mail = api.mails.at(-1)!;
    expect(mail.to).toBe("admin@acme.test");
    expect(mail.subject).not.toContain("Acme");
    expect(mail.text).toContain("Your sign-in code for Acme is 4821-7730");
    expect(
      api.sql.prepare("SELECT event, recipient, metadata, outcome FROM audit_events WHERE tenant_link_id = ? AND event = 'login_code_sent'").get(link.linkId),
    ).toEqual({ event: "login_code_sent", recipient: "admin@acme.test", metadata: '{"template":"login_code"}', outcome: response.body.message_id });
  });

  it("rejects unknown templates and params that do not match", async () => {
    const link = await activeTenant();
    for (const [template, params] of [
      ["login_code", { code: "<b>" }],
      ["login_code", {}],
      ["apns_certificate_expiring", { expires_at: "soon" }],
      ["admin_invite", {}],
    ] as const) {
      expect((await send(link, template, "admin@acme.test", params)).body.code).toBe("invalid_template_params");
    }
    expect((await send(link, "login_code", "a@b@c", { code: "123456" })).body.code).toBe("invalid_request");
  });

  it("caps login codes in their own buckets", async () => {
    const link = await activeTenant();
    seed(link.linkId, "login_code_sent", "admin@acme.test", TENANT_CAPS.loginCodesPerRecipient);
    expect((await send(link, "login_code", "admin@acme.test", { code: "123456" })).status).toBe(429);
    expect((await send(link, "login_code", "other@acme.test", { code: "123456" })).status).toBe(200);
    expect((await send(link, "apns_certificate_expiring", "admin@acme.test", { expires_at: api.now() })).status).toBe(200);
    seed(link.linkId, "login_code_sent", "many@acme.test", TENANT_CAPS.loginCodes);
    expect((await send(link, "login_code", "fresh@acme.test", { code: "123456" })).status).toBe(429);
  });

  it("caps other email per tenant (lower while trialing), per recipient and across tenants", async () => {
    const link = await activeTenant();
    const params = { expires_at: api.now() };
    seed(link.linkId, "email_sent", "admin@acme.test", TENANT_CAPS.emailsPerRecipient);
    expect((await send(link, "apns_certificate_expiring", "admin@acme.test", params)).status).toBe(429);

    seed(link.linkId, "email_sent", "bulk@acme.test", TENANT_CAPS.emailsTrialing - TENANT_CAPS.emailsPerRecipient - 1);
    expect((await send(link, "apns_certificate_expiring", "x@acme.test", params)).status).toBe(200);
    expect((await send(link, "apns_certificate_expiring", "y@acme.test", params)).status).toBe(429);
    api.stripe.setStatus(link.subscription.id, "active");
    await webhook("customer.subscription.updated", link.subscription.id);
    expect((await send(link, "apns_certificate_expiring", "y@acme.test", params)).status).toBe(200);

    seed("tl_someoneelse", "email_sent", "shared@example.com", TENANT_CAPS.emailsPerRecipientAllTenants);
    expect((await send(link, "apns_certificate_expiring", "shared@example.com", params)).status).toBe(429);
    expect((await send(link, "login_code", "shared@example.com", { code: "123456" })).status).toBe(200);
  });

  it("waits for UTC midnight when the shared email quota runs out, without counting the attempt", async () => {
    const link = await activeTenant();
    api.mailer.fail = () => Effect.fail(new MailError({ cause: { code: "E_DAILY_LIMIT_EXCEEDED" } }));
    api.advance(5 * HOUR);
    const failed = await send(link, "login_code", "admin@acme.test", { code: "123456" }, "outbox_mail");
    expect([failed.status, failed.body.code]).toEqual([503, "services_unavailable"]);
    expect(Number(failed.headers.get("retry-after"))).toBe(DAY - (api.now() % DAY));
    expect(auditCount("login_code_sent", link.linkId)).toBe(0);

    api.mailer.fail = null;
    expect((await send(link, "login_code", "admin@acme.test", { code: "123456" }, "outbox_mail")).status).toBe(200);
  });
});

// --- Re-keying and revocation -----------------------------------------------------------

describe("re-keying", () => {
  const rekeyCode = (link: { linkId: string; cookie: string }) =>
    api.request("POST", `${V1}/account/tenants/${link.linkId}/rekey-code`, undefined, { cookie: link.cookie });
  const rekey = (linkId: string, key: Key, code: string, options: SignOptions = {}) =>
    signed(
      "POST",
      `${V1}/tenant-links/${linkId}/rekey`,
      { public_key: key.base64, code, server_origin: "https://new.acme.test", local_tenant_id: "tnt_moved" },
      key,
      options,
    );

  it("swaps the key with the owner's one-time code and tells the owner", async () => {
    const link = await activeTenant();
    const issued = await rekeyCode(link);
    expect(issued.status).toBe(200);
    expect(issued.body.code).toMatch(/^([0-9A-HJKMNP-TV-Z]{4}-){6}[0-9A-HJKMNP-TV-Z]{4}$/);
    expect(issued.body.expires_at).toBe(api.now() + HOUR);
    const stranger = await signIn("stranger@example.com");
    expect((await api.request("POST", `${V1}/account/tenants/${link.linkId}/rekey-code`, undefined, { cookie: stranger.cookie })).status).toBe(404);

    const key = await newKey();
    const swapped = await rekey(link.linkId, key, issued.body.code, { requestId: "rekey_1" });
    expect([swapped.status, swapped.body]).toEqual([200, { link_id: link.linkId }]);
    // A retry after a lost response succeeds again.
    expect((await rekey(link.linkId, key, issued.body.code, { requestId: "rekey_1" })).status).toBe(200);

    expect((await asTenant(link)).body.code).toBe("link_key_replaced");
    const moved = await asTenant({ key, linkId: link.linkId });
    expect(moved.body).toMatchObject({ status: "active", server_origin: "https://new.acme.test", local_tenant_id: "tnt_moved" });

    const notice = api.mails.at(-1)!;
    expect(notice.to).toBe("owner@example.com");
    expect(notice.text).toContain("Old server: https://mdm.acme.test");
    expect(notice.text).toContain("New server: https://new.acme.test");
    expect(notice.text).toContain(`https://mattrax.test/services/account/tenants/${link.linkId}`);
    expect(auditCount("link_rekeyed", link.linkId)).toBe(1);

    // The code worked once.
    expect((await rekey(link.linkId, await newKey(), issued.body.code)).body.code).toBe("code_invalid");
    // After a second re-key the first key is forgotten entirely.
    const third = await newKey();
    expect((await rekey(link.linkId, third, (await rekeyCode(link)).body.code)).status).toBe(200);
    expect((await asTenant(link)).body.code).toBe("signature_invalid");
  });

  it("rejects wrong and expired codes", async () => {
    const link = await activeTenant();
    const { code } = (await rekeyCode(link)).body;
    expect((await rekey(link.linkId, await newKey(), "0000-0000-0000-0000-0000-0000-0000")).body.code).toBe("code_invalid");
    api.advance(HOUR);
    expect((await rekey(link.linkId, await newKey(), code)).body.code).toBe("code_invalid");
    expect((await asTenant(link)).status).toBe(200);
  });
});

describe("revocation", () => {
  it("revokes from the server, cancelling at period end", async () => {
    const link = await activeTenant();
    expect((await asTenant(link, "DELETE")).status).toBe(204);
    expect(api.stripe.subscriptions.get(link.subscription.id)!.cancel_at_period_end).toBe(true);
    const after = await asTenant(link);
    expect([after.status, after.body.code]).toEqual([403, "link_revoked"]);
    expect((await api.request("POST", `${V1}/account/tenants/${link.linkId}/rekey-code`, undefined, { cookie: link.cookie })).body.code).toBe(
      "link_revoked",
    );
    expect(auditCount("link_revoked", link.linkId)).toBe(1);
  });

  it("revokes from the account page and expires an open Checkout session", async () => {
    const link = await activeTenant();
    api.stripe.setStatus(link.subscription.id, "canceled");
    await webhook("customer.subscription.deleted", link.subscription.id);
    await api.request("POST", `${V1}/account/tenants/${link.linkId}/checkout`, undefined, { cookie: link.cookie });
    const session = latestSession();
    const revoked = await api.request("POST", `${V1}/account/tenants/${link.linkId}/revoke`, undefined, { cookie: link.cookie });
    expect(revoked.status).toBe(204);
    expect(api.stripe.sessions.get(session.id)!.status).toBe("expired");
    expect((await asTenant(link)).body.code).toBe("link_revoked");
  });
});

// --- Account pages ------------------------------------------------------------------------

describe("account tenants", () => {
  it("lists tenants and shows billing from Stripe", async () => {
    const link = await activeTenant();
    expect((await api.request("GET", `${V1}/account`, undefined, { cookie: link.cookie })).body.has_billing).toBe(true);
    const list = await api.request("GET", `${V1}/account/tenants`, undefined, { cookie: link.cookie });
    expect(list.body.tenants).toEqual([
      {
        link_id: link.linkId,
        tenant_name: "Acme",
        server_origin: "https://mdm.acme.test",
        status: "active",
        billing_status: "trialing",
        created_at: api.now(),
      },
    ]);
    const detail = await api.request("GET", `${V1}/account/tenants/${link.linkId}`, undefined, { cookie: link.cookie });
    expect(detail.body).toMatchObject({
      fingerprint: link.key.fingerprint,
      subscription: { status: "trialing", free_until: api.now() + 30 * DAY, cancel_at_period_end: false },
      can_resubscribe: false,
      rekey_code_expires_at: null,
    });
    const other = await signIn("other@example.com");
    expect((await api.request("GET", `${V1}/account/tenants/${link.linkId}`, undefined, { cookie: other.cookie })).status).toBe(404);
    expect((await api.request("GET", `${V1}/account/tenants`, undefined, { cookie: other.cookie })).body.tenants).toEqual([]);

    const portal = await api.request("POST", `${V1}/account/portal`, undefined, { cookie: link.cookie });
    expect(portal.body.url).toMatch(/^https:\/\/billing\.stripe\.test\/cus_/);
  });

  it("resubscribes a tenant whose subscription ended, without a free period", async () => {
    const link = await activeTenant();
    const live = await api.request("POST", `${V1}/account/tenants/${link.linkId}/checkout`, undefined, { cookie: link.cookie });
    expect(live.body.code).toBe("invalid_request");

    api.stripe.setStatus(link.subscription.id, "canceled");
    const checkout = await api.request("POST", `${V1}/account/tenants/${link.linkId}/checkout`, undefined, { cookie: link.cookie });
    expect(checkout.status).toBe(200);
    const session = latestSession();
    expect(session.trialDays).toBeNull();
    const subscription = api.stripe.complete(session.id);
    await checkoutReturn(session.id);
    expect(linkRow(link.linkId)).toMatchObject({ status: "active", stripe_subscription_id: subscription.id, stripe_status: "active" });
    expect((await asTenant(link)).headers.get("mattrax-billing-status")).toBe("active");
  });
});

describe("daily cron", () => {
  it("deletes pending links a day after they expire and clears expired re-key codes", async () => {
    const pending = await createLink();
    const link = await activeTenant();
    await api.request("POST", `${V1}/account/tenants/${link.linkId}/rekey-code`, undefined, { cookie: link.cookie });
    api.advance(2 * HOUR);
    await api.cron();
    expect(linkRow(pending.linkId)).toBeDefined();
    expect(linkRow(link.linkId).rekey_code_hash).toBeNull();
    api.advance(DAY);
    await api.cron();
    expect(linkRow(pending.linkId)).toBeUndefined();
    expect(linkRow(link.linkId)).toBeDefined();
  });

  it("re-syncs every subscription through the paginated list", async () => {
    const first = await activeTenant("first@example.com");
    const second = await activeTenant("second@example.com");
    api.stripe.pageSize.value = 1;
    api.stripe.setStatus(first.subscription.id, "past_due");
    api.stripe.setStatus(second.subscription.id, "unpaid");
    await api.cron();
    expect(api.stripe.calls.filter((call) => call.startsWith("listSubscriptions"))).toHaveLength(2);
    expect([linkRow(first.linkId).stripe_status, linkRow(second.linkId).stripe_status]).toEqual(["past_due", "unpaid"]);
  });
});