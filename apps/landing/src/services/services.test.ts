import { DatabaseSync } from "node:sqlite";
import { readFileSync } from "node:fs";
import { Clock, Effect, Layer } from "effect";
import { HttpRouter } from "effect/http";
import { beforeEach, describe, expect, it } from "vite-plus/test";
import { concat, encode } from "./der";
import { validateServerOrigin } from "./apns";
import { base64ToBytes, bytesToBase64 } from "./apple";
import { Mailer, MailError, ServicesConfig, Turnstile, Vendor } from "./platform";
import { ServicesRoutes } from "./server";
import { Database } from "./store";

/** Just enough of D1's API over node:sqlite to run the real migrations and queries. */
function sqliteD1(): D1Database {
  const db = new DatabaseSync(":memory:");
  db.exec(readFileSync(new URL("../../migrations/0001_services_apns.sql", import.meta.url), "utf8"));
  const prepare = (sql: string) => {
    const make = (args: unknown[]) => ({
      bind: (...next: unknown[]) => make(next),
      first: async () => (db.prepare(sql).get(...(args as never[])) as unknown) ?? null,
      all: async () => ({ results: db.prepare(sql).all(...(args as never[])) }),
      run: async () => ({ meta: { changes: Number(db.prepare(sql).run(...(args as never[])).changes) } }),
    });
    return make([]);
  };
  return { prepare } as unknown as D1Database;
}

// --- Minimal X.509 and PKCS#10 builders for test keys ----------------------

const seq = (...parts: Uint8Array<ArrayBuffer>[]) => encode(0x30, concat(...parts));
const int = (value: number) => encode(0x02, new Uint8Array([value]));
const sha256WithRsa = seq(
  encode(0x06, new Uint8Array([0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b])),
  encode(0x05, new Uint8Array()),
);
const bitString = (bytes: Uint8Array<ArrayBuffer>) => encode(0x03, concat(new Uint8Array([0]), bytes));
const utcTime = (value: string) => encode(0x17, new TextEncoder().encode(value));
const rsa = { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256", publicExponent: new Uint8Array([1, 0, 1]) };

async function rsaKey(bits = 2048) {
  const pair = (await crypto.subtle.generateKey({ ...rsa, modulusLength: bits }, true, ["sign", "verify"])) as CryptoKeyPair;
  const spki = new Uint8Array(await crypto.subtle.exportKey("spki", pair.publicKey));
  return { ...pair, spki };
}

async function signed(key: CryptoKey, tbs: Uint8Array<ArrayBuffer>) {
  const signature = new Uint8Array(await crypto.subtle.sign(rsa.name, key, tbs));
  return seq(tbs, sha256WithRsa, bitString(signature));
}

async function makeCsr(bits = 2048) {
  const key = await rsaKey(bits);
  const info = seq(int(0), seq(), key.spki, encode(0xa0, new Uint8Array()));
  return signed(key.privateKey, info);
}

const pem = (label: string, der: Uint8Array<ArrayBuffer>) =>
  `-----BEGIN ${label}-----\n${bytesToBase64(der).match(/.{1,64}/g)!.join("\n")}\n-----END ${label}-----\n`;

async function makeVendor() {
  const key = await rsaKey();
  const tbs = seq(
    encode(0xa0, int(2)),
    int(1),
    sha256WithRsa,
    seq(),
    seq(utcTime("260101000000Z"), utcTime("360101000000Z")),
    seq(),
    key.spki,
  );
  const certificate = await signed(key.privateKey, tbs);
  const pkcs8 = new Uint8Array(await crypto.subtle.exportKey("pkcs8", key.privateKey));
  return { certificatePem: pem("CERTIFICATE", certificate), keyPem: pem("PRIVATE KEY", pkcs8), publicKey: key.publicKey };
}

// --- Harness ---------------------------------------------------------------

const vendor = await makeVendor();

interface Harness {
  request(method: string, path: string, body?: unknown, ip?: string): Promise<{ status: number; body: any }>;
  emails: { to: string; code: string }[];
  advance(seconds: number): void;
  failEmail(fail: boolean): void;
}

function harness(): Harness {
  let now = Date.UTC(2026, 11, 21);
  let emailFails = false;
  const emails: { to: string; code: string }[] = [];
  const clock: Clock.Clock = {
    currentTimeMillisUnsafe: () => now,
    currentTimeMillis: Effect.sync(() => now),
    currentTimeNanosUnsafe: () => BigInt(now) * 1_000_000n,
    currentTimeNanos: Effect.sync(() => BigInt(now) * 1_000_000n),
    monotonicTimeNanosUnsafe: () => BigInt(now) * 1_000_000n,
    monotonicTimeNanos: Effect.sync(() => BigInt(now) * 1_000_000n),
    sleep: () => Effect.void,
  };
  const app = ServicesRoutes.pipe(
    Layer.provide([
      Layer.succeed(Database, sqliteD1()),
      Layer.succeed(ServicesConfig, { publicUrl: "https://mattrax.test", turnstileSiteKey: "site-key" }),
      Layer.succeed(Mailer, {
        sendCode: ({ to, code }) =>
          emailFails ? Effect.fail(new MailError({ cause: "down" })) : Effect.sync(() => void emails.push({ to, code })),
      }),
      Layer.succeed(Turnstile, { verify: (token) => Effect.succeed(token === "pass") }),
      Vendor.layerPem(vendor.certificatePem, vendor.keyPem),
      Layer.succeed(Clock.Clock, clock),
    ]),
  );
  const { handler } = HttpRouter.toWebHandler(app, { disableLogger: true });
  return {
    emails,
    advance: (seconds) => (now += seconds * 1000),
    failEmail: (fail) => (emailFails = fail),
    async request(method, path, body, ip = "192.0.2.1") {
      const response = await handler(
        new Request(`https://mattrax.test/services/api${path}`, {
          method,
          headers: { "content-type": "application/json", "cf-connecting-ip": ip },
          body: body === undefined ? undefined : JSON.stringify(body),
        }),
      );
      const text = await response.text();
      return { status: response.status, body: text ? JSON.parse(text) : null };
    },
  };
}

let api: Harness;
beforeEach(() => {
  api = harness();
});

async function createLink() {
  const csr = await makeCsr();
  const { status, body } = await api.request("POST", "/v1/apns/links", {
    csr_der: bytesToBase64(csr),
    tenant_name: "Acme School",
    server_origin: "https://mdm.acme.example/",
  });
  expect(status).toBe(200);
  return { csr, ...(body as { link_id: string; poll_token: string; verification_url: string }) };
}

async function verifiedSession(linkId: string, email = "admin@acme.example") {
  expect((await api.request("POST", `/v1/apns/links/${linkId}/email`, { email, turnstile_token: "pass" })).status).toBe(200);
  const code = api.emails.at(-1)!.code;
  const verified = await api.request("POST", `/v1/apns/links/${linkId}/verify`, { email, code, turnstile_token: "pass" });
  expect(verified.status).toBe(200);
  return verified.body.session_token as string;
}

describe("APNs signing links", () => {
  it("signs a CSR after email verification and returns the plist to the poller", async () => {
    const link = await createLink();
    expect(link.verification_url).toBe(`https://mattrax.test/services/link/${link.link_id}`);

    const summary = await api.request("GET", `/v1/apns/links/${link.link_id}/summary`);
    expect(summary.body).toMatchObject({ state: "pending", server_origin: "https://mdm.acme.example" });

    const session = await verifiedSession(link.link_id, "Admin@Acme.example");
    expect(api.emails[0]!.to).toBe("admin@acme.example");
    const approved = await api.request("POST", `/v1/apns/links/${link.link_id}/approve`, { session_token: session });
    expect(approved.body).toEqual({ state: "signed" });
    // Approving again is a no-op.
    expect((await api.request("POST", `/v1/apns/links/${link.link_id}/approve`, { session_token: session })).body).toEqual({
      state: "signed",
    });

    const status = await api.request("GET", `/v1/apns/links/${link.link_id}?poll_token=${link.poll_token}`);
    expect(status.body).toMatchObject({ state: "signed", verified_email: "admin@acme.example" });
    const plist = new TextDecoder().decode(base64ToBytes(status.body.plist));
    const [csr, signature] = [...plist.matchAll(/<data>([^<]+)<\/data>/g)].map((match) => base64ToBytes(match[1]!));
    expect(bytesToBase64(csr!)).toBe(bytesToBase64(link.csr));
    expect(await crypto.subtle.verify(rsa.name, vendor.publicKey, signature!, link.csr)).toBe(true);
    expect(plist).toContain(vendor.certificatePem.split("\n")[1]);
  });

  it("requires the poll token to read a link", async () => {
    const link = await createLink();
    const wrong = await api.request("GET", `/v1/apns/links/${link.link_id}?poll_token=nope`);
    expect(wrong.status).toBe(403);
  });

  it("rejects weak and malformed CSRs", async () => {
    const weak = await makeCsr(1024);
    for (const csr_der of [bytesToBase64(weak), "bm90IGEgY3Ny", "%%%"]) {
      const response = await api.request("POST", "/v1/apns/links", {
        csr_der,
        tenant_name: "Acme",
        server_origin: "https://mdm.acme.example",
      });
      expect(response.status).toBe(400);
      expect(response.body.code).toBe("invalid_csr");
    }
  });

  it("locks a code after five wrong attempts", async () => {
    const { link_id } = await createLink();
    const email = "admin@acme.example";
    await api.request("POST", `/v1/apns/links/${link_id}/email`, { email, turnstile_token: "pass" });
    const code = api.emails[0]!.code;
    const wrongCode = code === "000000" ? "000001" : "000000";
    const verify = (value: string) =>
      api.request("POST", `/v1/apns/links/${link_id}/verify`, { email, code: value, turnstile_token: "pass" });

    for (let attempt = 1; attempt < 5; attempt++) {
      expect((await verify(wrongCode)).body.message).toBe(`Incorrect code. ${5 - attempt} attempts remaining.`);
    }
    expect((await verify(wrongCode)).body.code).toBe("too_many_attempts");
    expect((await verify(code)).body.message).toMatch(/invalid or has expired/);
  });

  it("checks Turnstile before spending email quota", async () => {
    const { link_id } = await createLink();
    const send = (turnstile_token: string) =>
      api.request("POST", `/v1/apns/links/${link_id}/email`, { email: "a@acme.example", turnstile_token });
    for (let i = 0; i < 10; i++) expect((await send("fail")).status).toBe(403);
    for (let i = 0; i < 5; i++) expect((await send("pass")).status).toBe(200);
    expect((await send("pass")).body.code).toBe("rate_limited");
  });

  it("rate limits link creation per IP", async () => {
    const csr_der = bytesToBase64(await makeCsr());
    const create = (ip: string) =>
      api.request("POST", "/v1/apns/links", { csr_der, tenant_name: "Acme", server_origin: "https://a.example" }, ip);
    for (let i = 0; i < 20; i++) expect((await create("192.0.2.1")).status).toBe(200);
    expect((await create("192.0.2.1")).status).toBe(429);
    expect((await create("192.0.2.2")).status).toBe(200);
    api.advance(60 * 60);
    expect((await create("192.0.2.1")).status).toBe(200);
  });

  it("expires links and sessions", async () => {
    const link = await createLink();
    const session = await verifiedSession(link.link_id);
    api.advance(16 * 60);
    const late = await api.request("POST", `/v1/apns/links/${link.link_id}/approve`, { session_token: session });
    expect(late.body.code).toBe("session_expired");

    api.advance(15 * 60);
    const email = await api.request("POST", `/v1/apns/links/${link.link_id}/email`, {
      email: "a@acme.example",
      turnstile_token: "pass",
    });
    expect(email.status).toBe(410);
    const status = await api.request("GET", `/v1/apns/links/${link.link_id}?poll_token=${link.poll_token}`);
    expect(status.body.state).toBe("expired");
  });

  it("does not accept a session from another link", async () => {
    const first = await createLink();
    const second = await createLink();
    const session = await verifiedSession(first.link_id);
    const response = await api.request("POST", `/v1/apns/links/${second.link_id}/approve`, { session_token: session });
    expect(response.status).toBe(401);
  });

  it("invalidates the code when the email cannot be sent", async () => {
    const { link_id } = await createLink();
    api.failEmail(true);
    const response = await api.request("POST", `/v1/apns/links/${link_id}/email`, {
      email: "a@acme.example",
      turnstile_token: "pass",
    });
    expect(response.status).toBe(502);
    expect(response.body.code).toBe("email_failed");
  });

  it("reports health from the vendor identity", async () => {
    expect((await api.request("GET", "/health")).body).toEqual({ ok: true });
  });
});

describe("validateServerOrigin", () => {
  it.each([
    ["https://mdm.acme.example/", "https://mdm.acme.example"],
    ["http://localhost:9005", "http://localhost:9005"],
    ["https://[::1]:8443", "https://[::1]:8443"],
  ])("accepts %s", (input, expected) => expect(validateServerOrigin(input)).toBe(expected));

  it.each([
    "ftp://acme.example",
    "https://acme.example/path",
    "https://user@acme.example",
    "https://acme.example:0",
    "https://acme.example:70000",
    "https://-acme.example",
    "https://acme.example?x=1",
  ])("rejects %s", (input) => expect(validateServerOrigin(input)).toBeNull());
});
