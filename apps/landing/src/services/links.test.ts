import { Effect, Layer } from "effect";
import { HttpServerRequest } from "effect/http";
import { describe, expect, it } from "vite-plus/test";
import { createApproval, completeLink, heartbeat, unlinkMe } from "./links";
import { migratedDatabase, testServices } from "./test-d1";
import { HEADER_KEY_ID, HEADER_REQUEST_ID, HEADER_TIMESTAMP, authorizationHeader, canonicalRequest, sha256HexBytes } from "./signing";

const ORIGIN = "https://pki.example.com";
const TENANT = "contoso";
const ORG = "org_contoso";
const USER = "user_owner";

const seeded = () => {
  const db = migratedDatabase();
  db.prepare("INSERT INTO user (id, name, email, emailVerified, createdAt, updatedAt) VALUES (?1, 'Owner', 'owner@example.com', 1, 0, 0)").run(USER);
  db.prepare("INSERT INTO organization (id, name, slug, createdAt) VALUES (?1, 'Contoso', 'contoso', 0)").run(ORG);
  db.prepare("INSERT INTO member (id, organizationId, userId, role, createdAt) VALUES ('mem_1', ?1, ?2, 'owner', 0)").run(ORG, USER);
  return db;
};

const subscribe = (db: ReturnType<typeof migratedDatabase>) =>
  db
    .prepare(
      "INSERT INTO subscription (id, plan, referenceId, stripeCustomerId, stripeSubscriptionId, status) VALUES ('sub_1', 'services-self-hosted', ?1, 'cus_1', NULL, 'active')",
    )
    .run(ORG);

const runWith = <A, E>(db: ReturnType<typeof migratedDatabase>, effect: Effect.Effect<A, E, any>, request?: Request) => {
  const services = testServices(db);
  const withRequest = request
    ? Layer.merge(services, Layer.succeed(HttpServerRequest.HttpServerRequest, HttpServerRequest.fromWeb(request)))
    : services;
  return Effect.runPromise(effect.pipe(Effect.provide(withRequest as Layer.Layer<never>)) as Effect.Effect<A, E, never>);
};

const user = { id: USER, name: "Owner", email: "owner@example.com" };

const keyPair = async () => (await crypto.subtle.generateKey({ name: "ML-DSA-65" }, true, ["sign", "verify"])) as CryptoKeyPair;

const signedPost = async (path: string, body: string, keyId: string, privateKey: CryptoKey) => {
  const timestamp = String(Math.floor(Date.now() / 1000));
  const requestId = `req_${Math.random().toString(36).slice(2, 12)}`;
  const bodySha256 = await sha256HexBytes(new TextEncoder().encode(body));
  const canonical = canonicalRequest({ method: "POST", target: path, timestamp, requestId, bodySha256, keyId });
  const signature = new Uint8Array(await crypto.subtle.sign({ name: "ML-DSA-65" }, privateKey, new TextEncoder().encode(canonical)));
  return new Request(`https://mattrax.app${path}`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      [HEADER_KEY_ID]: keyId,
      [HEADER_REQUEST_ID]: requestId,
      [HEADER_TIMESTAMP]: timestamp,
      authorization: authorizationHeader(signature),
    },
    body,
  });
};

const signedDelete = async (path: string, keyId: string, privateKey: CryptoKey) => {
  const timestamp = String(Math.floor(Date.now() / 1000));
  const requestId = `req_${Math.random().toString(36).slice(2, 12)}`;
  const bodySha256 = await sha256HexBytes(new Uint8Array());
  const canonical = canonicalRequest({ method: "DELETE", target: path, timestamp, requestId, bodySha256, keyId });
  const signature = new Uint8Array(await crypto.subtle.sign({ name: "ML-DSA-65" }, privateKey, new TextEncoder().encode(canonical)));
  return new Request(`https://mattrax.app${path}`, {
    method: "DELETE",
    headers: {
      [HEADER_KEY_ID]: keyId,
      [HEADER_REQUEST_ID]: requestId,
      [HEADER_TIMESTAMP]: timestamp,
      authorization: authorizationHeader(signature),
    },
  });
};

const approve = async (db: ReturnType<typeof migratedDatabase>, keySha256: string) => {
  const result = await runWith(
    db,
    createApproval(
      user,
      {
        organization_id: ORG,
        origin: ORIGIN,
        tenant_id: TENANT,
        name: "Contoso",
        key_sha256: keySha256,
        requested_by: "admin@contoso.example",
        state: "opaque-state",
      },
      () => Effect.succeed("https://checkout.stripe.test/session"),
    ),
  );
  return result;
};

describe("link flow", () => {
  it("sends a self-hosted approval without a subscription to Checkout", async () => {
    const db = seeded();
    const pair = await keyPair();
    const keySha256 = await sha256HexBytes(new Uint8Array(await crypto.subtle.exportKey("raw-public" as "raw", pair.publicKey)));
    const result = await approve(db, keySha256);
    expect(result).toEqual({ checkout_url: "https://checkout.stripe.test/session" });
  });

  it("issues a code for a subscribed self-hosted approval, completes it once, and lets the server heartbeat and unlink", async () => {
    const db = seeded();
    subscribe(db);
    const serverKeys = await keyPair();
    const publicKey = new Uint8Array(await crypto.subtle.exportKey("raw-public" as "raw", serverKeys.publicKey));
    const keySha256 = await sha256HexBytes(publicKey);
    const approval = await approve(db, keySha256);
    if (!("redirect" in approval)) throw new Error("expected a redirect");
    const redirect = new URL(approval.redirect);
    expect(redirect.origin).toBe(ORIGIN);
    expect(redirect.pathname).toBe("/services/link/callback");
    expect(redirect.searchParams.get("state")).toBe("opaque-state");
    const code = redirect.searchParams.get("code") ?? "";

    const body = JSON.stringify({ code, public_key: Buffer.from(publicKey).toString("base64"), origin: ORIGIN, tenant_id: TENANT });
    const completion = await runWith(
      db,
      completeLink(JSON.parse(body)),
      await signedPost("/services/api/v1/tenant-links/complete", body, `sha256:${keySha256}`, serverKeys.privateKey),
    );
    expect(completion.link_id).toMatch(/^tl_/);
    expect(completion.organization_id).toBe(ORG);
    expect(completion.hosted).toBe(false);
    expect(completion.approver.user_id).toBe(USER);

    const retry = await runWith(
      db,
      completeLink(JSON.parse(body)),
      await signedPost("/services/api/v1/tenant-links/complete", body, `sha256:${keySha256}`, serverKeys.privateKey),
    );
    expect(retry.link_id).toBe(completion.link_id);

    const heartbeatBody = JSON.stringify({ origin: ORIGIN, version: "1.2.3", active_devices: 4, apns_expires_at: null, warnings: [] });
    const heartbeatResult = await runWith(
      db,
      heartbeat(JSON.parse(heartbeatBody)),
      await signedPost("/services/api/v1/tenant-links/me/heartbeat", heartbeatBody, completion.link_id, serverKeys.privateKey),
    );
    expect(heartbeatResult).toEqual({ billing_status: "active" });

    await runWith(db, unlinkMe(), await signedDelete("/services/api/v1/tenant-links/me", completion.link_id, serverKeys.privateKey));
    const row = db.prepare("SELECT status FROM tenant_links WHERE id = ?1").get(completion.link_id) as { status: string };
    expect(row.status).toBe("revoked");
  });

  it("refuses a completion whose key does not match the approval", async () => {
    const db = seeded();
    subscribe(db);
    const serverKeys = await keyPair();
    const other = await keyPair();
    const publicKey = new Uint8Array(await crypto.subtle.exportKey("raw-public" as "raw", serverKeys.publicKey));
    const keySha256 = await sha256HexBytes(publicKey);
    const approval = await approve(db, keySha256);
    if (!("redirect" in approval)) throw new Error("expected a redirect");
    const code = new URL(approval.redirect).searchParams.get("code") ?? "";
    const otherKey = new Uint8Array(await crypto.subtle.exportKey("raw-public" as "raw", other.publicKey));
    const body = JSON.stringify({ code, public_key: Buffer.from(otherKey).toString("base64"), origin: ORIGIN, tenant_id: TENANT });
    const outcome = await runWith(
      db,
      completeLink(JSON.parse(body)).pipe(Effect.match({ onFailure: (error) => error._tag, onSuccess: () => "linked" })),
      await signedPost("/services/api/v1/tenant-links/complete", body, `sha256:${await sha256HexBytes(otherKey)}`, other.privateKey),
    );
    expect(outcome).toBe("Forbidden");
  });

  it("ends a self-hosted link's signing when it is revoked, and refuses calls from it afterwards", async () => {
    const db = seeded();
    subscribe(db);
    const serverKeys = await keyPair();
    const publicKey = new Uint8Array(await crypto.subtle.exportKey("raw-public" as "raw", serverKeys.publicKey));
    const keySha256 = await sha256HexBytes(publicKey);
    const approval = await approve(db, keySha256);
    if (!("redirect" in approval)) throw new Error("expected a redirect");
    const code = new URL(approval.redirect).searchParams.get("code") ?? "";
    const body = JSON.stringify({ code, public_key: Buffer.from(publicKey).toString("base64"), origin: ORIGIN, tenant_id: TENANT });
    const completion = await runWith(
      db,
      completeLink(JSON.parse(body)),
      await signedPost("/services/api/v1/tenant-links/complete", body, `sha256:${keySha256}`, serverKeys.privateKey),
    );
    await runWith(db, unlinkMe(), await signedDelete("/services/api/v1/tenant-links/me", completion.link_id, serverKeys.privateKey));
    const heartbeatBody = JSON.stringify({ origin: ORIGIN, version: "1", active_devices: 0, apns_expires_at: null, warnings: [] });
    const outcome = await runWith(
      db,
      heartbeat(JSON.parse(heartbeatBody)).pipe(Effect.match({ onFailure: (error) => error.code, onSuccess: () => "ok" })),
      await signedPost("/services/api/v1/tenant-links/me/heartbeat", heartbeatBody, completion.link_id, serverKeys.privateKey),
    );
    expect(outcome).toBe("link_revoked");
  });
});
