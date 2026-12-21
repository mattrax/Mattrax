import { DatabaseSync } from "node:sqlite";
import { readdirSync, readFileSync } from "node:fs";
import { Clock, Effect, Layer } from "effect";
import { HttpRouter } from "effect/http";
import { beforeEach, describe, expect, it } from "vite-plus/test";
import {
  appleTrustStore,
  assembleCsr,
  base64ToBytes,
  bytesToBase64,
  csrPublicKey,
  decodePem,
  type TrustStore,
  validateRsaCsr,
  vendorCsrInfo,
} from "./apple";
import {
  concat,
  encode,
  encodeBitString,
  encodeNull,
  encodeOid,
  encodeSequence,
  encodeSet,
  encodeUtf8,
} from "./der";
import { BurstLimit, MailError, Mailer, type Mail, ServicesConfig, Vendor, VendorTrust } from "./platform";
import { dailyCron } from "./cron";
import { servicesNextPath } from "./paths";
import { EMAIL_DAILY_QUOTA } from "./email";
import { ServicesRoutes } from "./server";
import { AccountStore, AuditStore, Database, VendorStore } from "./store";
import { signPushCsr } from "./vendor";
import { issuedBy, parseCertificate } from "./x509";

/** Just enough of D1's API over node:sqlite to run the real migrations and queries. */
function migratedDatabase(): DatabaseSync {
  const db = new DatabaseSync(":memory:");
  const migrations = new URL("../../migrations/", import.meta.url);
  for (const file of readdirSync(migrations).filter((name) => name.endsWith(".sql")).sort()) {
    db.exec(readFileSync(new URL(file, migrations), "utf8"));
  }
  return db;
}

function sqliteD1(db: DatabaseSync): D1Database {
  const statement = (sql: string, args: unknown[]) => ({
    sql,
    args,
    bind: (...next: unknown[]) => statement(sql, next),
    first: async () => (db.prepare(sql).get(...(args as never[])) as unknown) ?? null,
    all: async () => ({ results: db.prepare(sql).all(...(args as never[])) }),
    run: async () => ({ meta: { changes: Number(db.prepare(sql).run(...(args as never[])).changes) } }),
  });
  const batch = async (statements: ReturnType<typeof statement>[]) => {
    db.exec("BEGIN");
    try {
      const results = [];
      for (const item of statements) results.push(await item.run());
      db.exec("COMMIT");
      return results;
    } catch (error) {
      db.exec("ROLLBACK");
      throw error;
    }
  };
  return { prepare: (sql: string) => statement(sql, []), batch } as unknown as D1Database;
}

// --- Test keys and certificates ------------------------------------------------

const DAY = 24 * 60 * 60;
const TEAM_ID = "TEAM123456";
const START = Date.UTC(2026, 11, 21) / 1000;
const rsa = { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" };

const rsaKey = async (bits = 2048) =>
  (await crypto.subtle.generateKey({ ...rsa, modulusLength: bits, publicExponent: new Uint8Array([1, 0, 1]) }, true, [
    "sign",
    "verify",
  ])) as CryptoKeyPair;
const p384Key = async () =>
  (await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-384" }, true, ["sign", "verify"])) as CryptoKeyPair;
const spkiOf = async (key: CryptoKey) => new Uint8Array(await crypto.subtle.exportKey("spki", key));

const name = (...attributes: [string, string][]) =>
  encodeSequence(...attributes.map(([type, value]) => encodeSet(encodeSequence(encodeOid(type), encodeUtf8(value)))));
const CN = "2.5.4.3";
const OU = "2.5.4.11";
const O = "2.5.4.10";

function utcTime(seconds: number) {
  const iso = new Date(seconds * 1000).toISOString();
  const text = `${iso.slice(2, 4)}${iso.slice(5, 7)}${iso.slice(8, 10)}${iso.slice(11, 13)}${iso.slice(14, 16)}${iso.slice(17, 19)}Z`;
  return encode(0x17, new TextEncoder().encode(text));
}

/** ECDSA in WebCrypto is `r || s`; X.509 wants `SEQUENCE { r, s }`. */
function ecdsaDer(raw: Uint8Array) {
  const integer = (bytes: Uint8Array) => {
    let start = 0;
    while (start < bytes.length - 1 && bytes[start] === 0) start++;
    const trimmed = bytes.subarray(start);
    return encode(0x02, trimmed[0]! & 0x80 ? concat(new Uint8Array([0]), trimmed) : concat(trimmed));
  };
  const half = raw.length / 2;
  return encodeSequence(integer(raw.subarray(0, half)), integer(raw.subarray(half)));
}

interface Issuer {
  readonly key: CryptoKey;
  readonly name: Uint8Array<ArrayBuffer>;
}

async function issue(options: {
  issuer: Issuer;
  subject: Uint8Array<ArrayBuffer>;
  spki: Uint8Array<ArrayBuffer>;
  notBefore: number;
  notAfter: number;
  ca?: boolean;
}) {
  const ecdsa = options.issuer.key.algorithm.name === "ECDSA";
  const algorithm = ecdsa
    ? encodeSequence(encodeOid("1.2.840.10045.4.3.3"))
    : encodeSequence(encodeOid("1.2.840.113549.1.1.11"), encodeNull());
  const basicConstraints = encodeSequence(
    encodeOid("2.5.29.19"),
    encode(0x04, options.ca ? encodeSequence(encode(0x01, new Uint8Array([0xff]))) : encodeSequence()),
  );
  const tbs = encodeSequence(
    encode(0xa0, encode(0x02, new Uint8Array([2]))),
    encode(0x02, crypto.getRandomValues(new Uint8Array(8)).map((byte, i) => (i === 0 ? byte & 0x7f : byte))),
    algorithm,
    options.issuer.name,
    encodeSequence(utcTime(options.notBefore), utcTime(options.notAfter)),
    options.subject,
    options.spki,
    encode(0xa3, encodeSequence(basicConstraints)),
  );
  const raw = new Uint8Array(
    await crypto.subtle.sign(ecdsa ? { name: "ECDSA", hash: "SHA-384" } : rsa.name, options.issuer.key, tbs),
  );
  return encodeSequence(tbs, algorithm, encodeBitString(ecdsa ? ecdsaDer(raw) : raw));
}

// An RSA root and an ECDSA P-384 intermediate, like Apple Root CA and WWDR G6's mix.
const vendorKey = await rsaKey();
const rootKey = await rsaKey();
const root: Issuer = { key: rootKey.privateKey, name: name([CN, "Test Root CA"]) };
const intermediateKey = await p384Key();
const intermediate: Issuer = { key: intermediateKey.privateKey, name: name([CN, "Test WWDR"], [OU, "G6"]) };
const trust: TrustStore = {
  roots: [
    parseCertificate(
      await issue({ issuer: root, subject: root.name, spki: await spkiOf(rootKey.publicKey), notBefore: 0, notAfter: START + 3650 * DAY, ca: true }),
    ),
  ],
  intermediates: [
    parseCertificate(
      await issue({
        issuer: root,
        subject: intermediate.name,
        spki: await spkiOf(intermediateKey.publicKey),
        notBefore: 0,
        notAfter: START + 3650 * DAY,
        ca: true,
      }),
    ),
  ],
};

interface VendorCertificateOptions {
  issuer?: Issuer;
  subject?: Uint8Array<ArrayBuffer>;
  spki?: Uint8Array<ArrayBuffer>;
  notBefore?: number;
  notAfter?: number;
}

const vendorSubject = (teamId = TEAM_ID, commonName = "MDM Vendor: Mattrax") => name([CN, commonName], [OU, teamId], [O, "Mattrax"]);

async function vendorCertificate(now: number, options: VendorCertificateOptions = {}) {
  return issue({
    issuer: options.issuer ?? intermediate,
    subject: options.subject ?? vendorSubject(),
    spki: options.spki ?? (await spkiOf(vendorKey.publicKey)),
    notBefore: options.notBefore ?? now - DAY,
    notAfter: options.notAfter ?? now + 365 * DAY,
  });
}

async function makeCsr(bits = 2048) {
  const key = await rsaKey(bits);
  const info = vendorCsrInfo(await spkiOf(key.publicKey));
  return assembleCsr(info, new Uint8Array(await crypto.subtle.sign(rsa.name, key.privateKey, info)));
}

// --- Harness -------------------------------------------------------------------

interface RequestOptions {
  raw?: string;
  /** Defaults to 192.0.2.1. */
  ip?: string;
  /** Defaults to the Services origin; null sends none. */
  origin?: string | null;
  cookie?: string;
}

interface Harness {
  now(): number;
  advance(seconds: number): void;
  mails: Mail[];
  burstAllowed: { value: boolean };
  sql: DatabaseSync;
  request(
    method: string,
    path: string,
    body?: unknown,
    options?: RequestOptions,
  ): Promise<{ status: number; body: any; text: string; headers: Headers }>;
  cron(): Promise<void>;
  run<A, E>(effect: Effect.Effect<A, E, VendorStore | Vendor | VendorTrust>): Promise<A>;
}

function harness(): Harness {
  let now = START * 1000;
  const mails: Mail[] = [];
  const burstAllowed = { value: true };
  const sql = migratedDatabase();
  const clock: Clock.Clock = {
    currentTimeMillisUnsafe: () => now,
    currentTimeMillis: Effect.sync(() => now),
    currentTimeNanosUnsafe: () => BigInt(now) * 1_000_000n,
    currentTimeNanos: Effect.sync(() => BigInt(now) * 1_000_000n),
    monotonicTimeNanosUnsafe: () => BigInt(now) * 1_000_000n,
    monotonicTimeNanos: Effect.sync(() => BigInt(now) * 1_000_000n),
    sleep: () => Effect.void,
  };
  const services = Layer.mergeAll(
    Layer.succeed(Database, sqliteD1(sql)),
    Layer.succeed(ServicesConfig, { publicUrl: "https://mattrax.test", appleTeamId: TEAM_ID, operatorEmail: "ops@mattrax.test" }),
    Layer.succeed(Mailer, { send: (mail) => Effect.sync(() => (mails.push(mail), null)) }),
    Layer.succeed(BurstLimit, { allow: () => Effect.sync(() => burstAllowed.value) }),
    Layer.succeed(VendorTrust, trust),
    Vendor.layerMemory(vendorKey),
    Layer.succeed(Clock.Clock, clock),
  );
  const { handler } = HttpRouter.toWebHandler(ServicesRoutes.pipe(Layer.provide(services)), { disableLogger: true });
  const cronLayer = Layer.mergeAll(VendorStore.layer, AccountStore.layer, AuditStore.layer).pipe(
    Layer.provideMerge(services),
  );
  const run = <A, E>(effect: Effect.Effect<A, E, any>) =>
    Effect.runPromise(effect.pipe(Effect.provide(cronLayer), Effect.provideService(Clock.Clock, clock)) as Effect.Effect<A, E>);
  return {
    now: () => Math.floor(now / 1000),
    advance: (seconds) => (now += seconds * 1000),
    mails,
    burstAllowed,
    sql,
    cron: () => run(dailyCron()),
    run,
    async request(method, path, body, options = {}) {
      const headers = new Headers({ "content-type": "application/json", "cf-connecting-ip": options.ip ?? "192.0.2.1" });
      const origin = options.origin === undefined ? "https://mattrax.test" : options.origin;
      if (origin !== null) headers.set("origin", origin);
      if (options.cookie) headers.set("cookie", options.cookie);
      const response = await handler(
        new Request(`https://mattrax.test${path}`, {
          method,
          headers,
          body: options.raw ?? (body === undefined ? undefined : JSON.stringify(body)),
        }),
      );
      const text = await response.text();
      let parsed: unknown = null;
      try {
        parsed = JSON.parse(text);
      } catch {}
      return { status: response.status, body: parsed, text, headers: response.headers };
    },
  };
}

let api: Harness;
beforeEach(() => {
  api = harness();
});

const latestToken = () => /#token=([A-Za-z0-9_-]+)/.exec(api.mails.at(-1)!.text)![1]!;
const upload = (certificate: Uint8Array<ArrayBuffer>, token = latestToken()) =>
  api.request("POST", "/services/vendor/certificate", { token, certificate: bytesToBase64(certificate) });
const health = () => api.request("GET", "/services/api/v1/health");

/** Run the first cron and upload a valid certificate for its CSR. */
async function goLive() {
  await api.cron();
  const response = await upload(await vendorCertificate(api.now()));
  expect(response.status).toBe(200);
  return response.body.not_after as number;
}

describe("vendor certificate renewal", () => {
  it("builds a CSR for the vendor key and emails the operator an upload link", async () => {
    expect((await health()).status).toBe(503);
    await api.cron();

    expect(api.mails).toHaveLength(1);
    expect(api.mails[0]!.to).toBe("ops@mattrax.test");
    expect(api.mails[0]!.text).toContain("https://mattrax.test/services/vendor#token=");

    const csr = await api.request("GET", "/services/vendor/csr");
    expect(csr.status).toBe(200);
    const der = decodePem(csr.text).find((block) => block.label === "CERTIFICATE REQUEST")!.der;
    await validateRsaCsr(der);
    expect(bytesToBase64(csrPublicKey(der))).toBe(bytesToBase64(await spkiOf(vendorKey.publicKey)));

    // While pending, each day gets a fresh link for the same CSR.
    const firstToken = latestToken();
    await api.cron();
    expect(api.mails).toHaveLength(2);
    expect(latestToken()).not.toBe(firstToken);
    expect((await api.request("GET", "/services/vendor/csr")).text).toBe(csr.text);
  });

  it("makes an accepted certificate live and retires the upload links", async () => {
    await api.cron();
    const token = latestToken();
    const response = await upload(await vendorCertificate(api.now()), token);
    expect(response.status).toBe(200);
    expect(response.body.not_after).toBe(api.now() + 365 * DAY);

    expect((await health()).body).toEqual({ ok: true });
    expect(api.mails.at(-1)!.subject).toBe("Mattrax MDM vendor certificate renewed");
    expect((await api.request("GET", "/services/vendor/csr")).status).toBe(404);
    expect((await upload(await vendorCertificate(api.now()), token)).body.code).toBe("code_invalid");
  });

  it.each<[string, (now: number) => Promise<Uint8Array<ArrayBuffer>>, string]>([
    ["another Apple team", (now) => vendorCertificate(now, { subject: vendorSubject("OTHERTEAM1") }), "team"],
    ["another key", async (now) => vendorCertificate(now, { spki: await spkiOf((await rsaKey()).publicKey) }), "pending CSR"],
    ["an untrusted issuer", async (now) => vendorCertificate(now, { issuer: { key: (await p384Key()).privateKey, name: intermediate.name } }), "Apple"],
    ["a certificate that is not valid yet", (now) => vendorCertificate(now, { notBefore: now + DAY }), "not valid yet"],
    ["another certificate type", (now) => vendorCertificate(now, { subject: vendorSubject(TEAM_ID, "Apple Development: Mattrax") }), "MDM vendor"],
  ])("rejects %s", async (_, make, message) => {
    await api.cron();
    const response = await upload(await make(api.now()));
    expect(response.status).toBe(400);
    expect(response.body.code).toBe("invalid_request");
    expect(response.body.message).toContain(message);
    expect((await health()).status).toBe(503);
  });

  it("requires an unexpired upload token", async () => {
    await api.cron();
    const certificate = await vendorCertificate(api.now());
    expect((await upload(certificate, "not-a-token")).status).toBe(403);
    api.advance(3 * DAY);
    expect((await upload(certificate)).body.code).toBe("code_invalid");
  });

  it("limits the upload's size and bursts", async () => {
    await api.cron();
    const large = await api.request("POST", "/services/vendor/certificate", undefined, {
      raw: JSON.stringify({ token: latestToken(), certificate: "A".repeat(20_000) }),
    });
    expect(large.status).toBe(413);
    api.burstAllowed.value = false;
    expect((await upload(await vendorCertificate(api.now()))).status).toBe(429);
  });

  it("renews 30 days ahead, fails health 7 days ahead and only accepts a later certificate", async () => {
    const notAfter = await goLive();
    const mailsAfterLive = api.mails.length;

    api.advance(notAfter - api.now() - 31 * DAY);
    await api.cron();
    expect(api.mails).toHaveLength(mailsAfterLive);

    api.advance(2 * DAY);
    await api.cron();
    expect(api.mails.at(-1)!.subject).toContain("Renew");
    expect((await health()).status).toBe(200);

    const sooner = await upload(await vendorCertificate(api.now(), { notAfter }));
    expect(sooner.body.message).toContain("no later than the live one");

    api.advance(23 * DAY);
    expect((await health()).status).toBe(503);

    // The earlier links have expired by now; the daily email carries a fresh one.
    await api.cron();
    expect((await upload(await vendorCertificate(api.now()))).status).toBe(200);
    expect((await health()).status).toBe(200);
  });
});

describe("APNs CSR signing", () => {
  it("is unavailable until a vendor certificate is live", async () => {
    const exit = await api.run(Effect.exit(signPushCsr(await makeCsr())));
    expect(JSON.stringify(exit)).toContain("services_unavailable");
  });

  it("signs with the vendor key and carries the chain that issued the live certificate", async () => {
    await goLive();
    const csr = await makeCsr();
    const plist = new TextDecoder().decode(await api.run(signPushCsr(csr)));
    const [csrData, signature] = [...plist.matchAll(/<data>([^<]+)<\/data>/g)].map((match) => base64ToBytes(match[1]!));
    expect(bytesToBase64(csrData!)).toBe(bytesToBase64(csr));
    expect(await crypto.subtle.verify(rsa.name, vendorKey.publicKey, signature!, csr)).toBe(true);
    const chain = decodePem(plist.replace(/&#10;/g, "\n")).map((block) => parseCertificate(block.der));
    expect(chain.map((certificate) => certificate.subjectDer.length)).toEqual([
      chain[0]!.subjectDer.length,
      trust.intermediates[0]!.subjectDer.length,
      trust.roots[0]!.subjectDer.length,
    ]);
    expect(await issuedBy(chain[0]!, trust.intermediates[0]!)).toBe(true);
  });

  it("rejects weak CSRs", async () => {
    await goLive();
    const exit = await api.run(Effect.exit(signPushCsr(await makeCsr(1024))));
    expect(JSON.stringify(exit)).toContain("invalid_request");
  });
});

describe("KMS vendor key", () => {
  it("signs the SHA-256 digest with PKCS#1 v1.5 in the key's region", async () => {
    const requests: { url: string; target: string | null; body: any }[] = [];
    const aws = {
      fetch: async (url: string, init: RequestInit) => {
        requests.push({ url, target: new Headers(init.headers).get("x-amz-target"), body: JSON.parse(init.body as string) });
        return Response.json({ Signature: bytesToBase64(new Uint8Array([1, 2, 3])) });
      },
    } as unknown as AwsCredentialBinding;
    const keyArn = "arn:aws:kms:us-east-1:123456789012:key/mrk-1234";
    const message = new TextEncoder().encode("csr");
    const signature = await Effect.runPromise(
      Effect.gen(function* () {
        const vendor = yield* Vendor;
        return yield* vendor.sign(message);
      }).pipe(Effect.provide(Vendor.layerKms(aws, keyArn))),
    );
    expect([...signature]).toEqual([1, 2, 3]);
    expect(requests).toEqual([
      {
        url: "https://kms.us-east-1.amazonaws.com/",
        target: "TrentService.Sign",
        body: {
          KeyId: keyArn,
          Message: bytesToBase64(new Uint8Array(await crypto.subtle.digest("SHA-256", message))),
          MessageType: "DIGEST",
          SigningAlgorithm: "RSASSA_PKCS1_V1_5_SHA_256",
        },
      },
    ]);
  });
});

// --- Services accounts ---------------------------------------------------------

const AUTH = "/services/api/v1/auth";
const latestCode = () => /sign-in code is (\d{8})/.exec(api.mails.at(-1)!.text)![1]!;

async function startLogin(email: string, options: RequestOptions = {}) {
  return api.request("POST", `${AUTH}/email/start`, { email }, options);
}

/** Request a code and return its login ID, asserting it was sent. */
async function requestCode(email: string, options: RequestOptions = {}) {
  const response = await startLogin(email, options);
  expect(response.status).toBe(200);
  return response.body.login_id as string;
}

const verify = (login_id: string, code: string, options: RequestOptions = {}) =>
  api.request("POST", `${AUTH}/email/verify`, { login_id, code }, options);

/** A code that differs from the real one. */
const wrong = (code: string) => String((Number(code) + 1) % 100_000_000).padStart(8, "0");

async function signIn(email: string) {
  const loginId = await requestCode(email);
  const response = await verify(loginId, latestCode());
  expect(response.status).toBe(200);
  const cookie = response.headers.get("set-cookie")!.split(";")[0]!;
  return { account: response.body as { id: string; email: string }, cookie };
}

describe("Services account login", () => {
  it("signs in with an emailed code and sets a host-only session cookie", async () => {
    const loginId = await requestCode("  Person@Example.COM ");
    expect(api.mails.at(-1)!.to).toBe("person@example.com");
    expect(api.mails.at(-1)!.subject).not.toContain(latestCode());

    const response = await verify(loginId, latestCode());
    expect(response.status).toBe(200);
    expect(response.body).toEqual({ id: expect.stringMatching(/^acc_/), email: "person@example.com" });
    expect(response.headers.get("set-cookie")).toMatch(
      /^__Host-mattrax_session=[A-Za-z0-9_-]{43}; Path=\/; Max-Age=2592000; HttpOnly; Secure; SameSite=Lax$/,
    );
    const cookie = response.headers.get("set-cookie")!.split(";")[0]!;

    expect((await api.request("GET", `${AUTH}/session`, undefined, { cookie })).body).toEqual(response.body);
    expect((await api.request("GET", "/services/api/v1/account", undefined, { cookie })).body).toEqual(response.body);

    // A code works once, and a later login reaches the same account.
    expect((await verify(loginId, latestCode())).body.code).toBe("code_invalid");
    expect((await signIn("person@example.com")).account.id).toBe(response.body.id);
  });

  it("only stores hashes of codes and session tokens", async () => {
    const loginId = await requestCode("person@example.com");
    const code = latestCode();
    const token = (await verify(loginId, code)).headers.get("set-cookie")!.split(";")[0]!.split("=")[1]!;
    const dump = JSON.stringify([
      api.sql.prepare("SELECT * FROM account_login_codes").all(),
      api.sql.prepare("SELECT * FROM account_sessions").all(),
    ]);
    expect(dump).not.toContain(code);
    expect(dump).not.toContain(token);
  });

  it("expires codes after 10 minutes and sessions after 30 days", async () => {
    const loginId = await requestCode("person@example.com");
    api.advance(10 * 60);
    expect((await verify(loginId, latestCode())).body.code).toBe("code_invalid");

    const { cookie } = await signIn("person@example.com");
    api.advance(30 * DAY);
    expect((await api.request("GET", "/services/api/v1/account", undefined, { cookie })).status).toBe(401);
  });

  it("logs out by deleting the session", async () => {
    const { cookie } = await signIn("person@example.com");
    const response = await api.request("POST", `${AUTH}/logout`, undefined, { cookie });
    expect(response.status).toBe(204);
    expect(response.headers.get("set-cookie")).toMatch(/^__Host-mattrax_session=; Path=\/; Max-Age=0;/);
    expect((await api.request("GET", `${AUTH}/session`, undefined, { cookie })).status).toBe(401);
  });

  it("answers 401 unauthenticated without a valid session", async () => {
    for (const cookie of [undefined, "__Host-mattrax_session=forged", "mattrax_session=forged"]) {
      const response = await api.request("GET", "/services/api/v1/account", undefined, { cookie });
      expect(response.status).toBe(401);
      expect(response.body.code).toBe("unauthenticated");
    }
  });

  it("rejects browser POSTs without our Origin", async () => {
    const { cookie } = await signIn("person@example.com");
    const loginId = await requestCode("person@example.com");
    for (const origin of [null, "https://evil.test", "http://mattrax.test"]) {
      const responses = [
        await startLogin("person@example.com", { origin }),
        await verify(loginId, latestCode(), { origin }),
        await api.request("POST", `${AUTH}/logout`, undefined, { origin, cookie }),
        await api.request("POST", "/services/vendor/certificate", { token: "x", certificate: "x" }, { origin }),
      ];
      expect(responses.map((response) => [response.status, response.body.code])).toEqual(
        Array(4).fill([403, "forbidden"]),
      );
    }
    // The rejected logout left the session alone.
    expect((await api.request("GET", `${AUTH}/session`, undefined, { cookie })).status).toBe(200);
  });

  it("does not reveal whether an email has an account", async () => {
    await signIn("member@example.com");
    const strip = (response: { status: number; body: any; headers: Headers }) => ({
      status: response.status,
      keys: Object.keys(response.body ?? {}).sort(),
      cookie: response.headers.has("set-cookie"),
    });
    const member = await startLogin("member@example.com");
    const stranger = await startLogin("stranger@example.com");
    expect(strip(member)).toEqual(strip(stranger));
    expect(strip(await verify(member.body.login_id, "00000000"))).toEqual(
      strip(await verify(stranger.body.login_id, "00000000")),
    );
  });

  it("validates the email and code", async () => {
    expect((await startLogin("not an email")).body.code).toBe("invalid_request");
    expect((await verify("lc_x", "1234")).body.code).toBe("invalid_request");
    expect((await verify("lc_unknown", "12345678")).body.code).toBe("code_invalid");
  });

  it("absorbs bursts per IP", async () => {
    api.burstAllowed.value = false;
    const response = await startLogin("person@example.com");
    expect(response.status).toBe(429);
    expect(response.headers.get("retry-after")).toBe("60");
    expect(api.mails).toHaveLength(0);
  });
});

describe("login code caps", () => {
  const ipFor = (n: number) => `10.${n}.0.1`;

  async function expectCapped(email: string, options: RequestOptions = {}) {
    const response = await startLogin(email, options);
    expect(response.status).toBe(429);
    expect(response.body.code).toBe("rate_limited");
    expect(Number(response.headers.get("retry-after"))).toBeGreaterThan(0);
    return Number(response.headers.get("retry-after"));
  }

  it("allows 5 an hour and 10 a day per recipient and network", async () => {
    for (let i = 0; i < 5; i++) await requestCode("person@example.com", { ip: `192.0.2.${i}` });
    expect(await expectCapped("person@example.com", { ip: "192.0.2.200" })).toBe(60 * 60);
    // Another /24, or another recipient, is not affected.
    await requestCode("person@example.com", { ip: "192.0.3.1" });
    await requestCode("other@example.com");

    api.advance(60 * 60);
    for (let i = 0; i < 5; i++) await requestCode("person@example.com");
    expect(await expectCapped("person@example.com")).toBe(DAY - 60 * 60);
  });

  it("treats an IPv6 /64 as one network", async () => {
    for (let i = 0; i < 5; i++) await requestCode("person@example.com", { ip: `2001:db8:1:2::${i + 1}` });
    await expectCapped("person@example.com", { ip: "2001:db8:1:2:ffff:ffff:ffff:ffff" });
    await requestCode("person@example.com", { ip: "2001:db8:1:3::1" });
  });

  it("allows 100 a day per recipient from any network", async () => {
    for (let i = 0; i < 100; i++) await requestCode("person@example.com", { ip: `10.0.${Math.floor(i / 5)}.1` });
    await expectCapped("person@example.com", { ip: "10.1.0.1" });
  });

  it("allows 30 a day per network", async () => {
    for (let i = 0; i < 30; i++) await requestCode(`person${i}@example.com`);
    await expectCapped("someone@example.com");
    await requestCode("someone@example.com", { ip: "192.0.3.1" });
  });

  it("allows 1,000 a day in total", async () => {
    for (let i = 0; i < 1000; i++) await requestCode(`person${i}@example.com`, { ip: ipFor(Math.floor(i / 20)) });
    await expectCapped("someone@example.com", { ip: "203.0.113.1" });
    api.advance(DAY);
    await requestCode("someone@example.com", { ip: "203.0.113.1" });
  });

  it("does not count codes that could not be sent", async () => {
    const failing = Layer.succeed(Mailer, { send: () => Effect.fail(new MailError({ cause: { code: "E_DAILY_LIMIT_EXCEEDED" } })) });
    const { handler } = HttpRouter.toWebHandler(
      ServicesRoutes.pipe(
        Layer.provide(
          Layer.mergeAll(
            Layer.succeed(Database, sqliteD1(api.sql)),
            Layer.succeed(ServicesConfig, { publicUrl: "https://mattrax.test", appleTeamId: TEAM_ID, operatorEmail: "ops@mattrax.test" }),
            failing,
            Layer.succeed(BurstLimit, { allow: () => Effect.succeed(true) }),
            Layer.succeed(VendorTrust, trust),
          ),
        ),
      ),
      { disableLogger: true },
    );
    const response = await handler(
      new Request(`https://mattrax.test${AUTH}/email/start`, {
        method: "POST",
        headers: { "content-type": "application/json", origin: "https://mattrax.test", "cf-connecting-ip": "192.0.2.1" },
        body: JSON.stringify({ email: "person@example.com" }),
      }),
    );
    expect(response.status).toBe(503);
    expect(((await response.json()) as { code: string }).code).toBe("services_unavailable");
    expect(Number(response.headers.get("retry-after"))).toBeGreaterThan(0);
    expect(api.sql.prepare("SELECT count(*) AS n FROM account_login_codes").get()).toEqual({ n: 0 });
  });
});

describe("login attempt limits", () => {
  it("kills a code after 5 wrong attempts", async () => {
    const loginId = await requestCode("person@example.com");
    const code = latestCode();
    for (let i = 0; i < 5; i++) expect((await verify(loginId, wrong(code))).body.code).toBe("code_invalid");
    expect((await verify(loginId, code)).body.code).toBe("code_invalid");
  });

  it("allows 20 wrong attempts a day per recipient and network", async () => {
    for (let i = 0; i < 4; i++) {
      const loginId = await requestCode("person@example.com", { ip: `192.0.2.${i}` });
      for (let j = 0; j < 5; j++) await verify(loginId, wrong(latestCode()));
    }
    const blocked = await requestCode("person@example.com");
    const response = await verify(blocked, latestCode());
    expect(response.status).toBe(429);
    expect(response.body.code).toBe("rate_limited");
    expect(Number(response.headers.get("retry-after"))).toBeGreaterThan(0);

    // The owner on another network can still sign in.
    const owner = await requestCode("person@example.com", { ip: "203.0.113.7" });
    expect((await verify(owner, latestCode(), { ip: "203.0.113.7" })).status).toBe(200);
  });

  it("allows 200 wrong attempts a day per recipient from any network", async () => {
    for (let network = 0; network < 10; network++) {
      for (let i = 0; i < 4; i++) {
        const ip = `10.0.${network}.1`;
        const loginId = await requestCode("person@example.com", { ip });
        for (let j = 0; j < 5; j++) expect((await verify(loginId, wrong(latestCode()), { ip })).status).toBe(403);
      }
    }
    const loginId = await requestCode("person@example.com", { ip: "203.0.113.7" });
    expect((await verify(loginId, latestCode(), { ip: "203.0.113.7" })).status).toBe(429);
    // Another recipient is not affected.
    expect((await signIn("other@example.com")).account.email).toBe("other@example.com");
  });
});

describe("daily cron", () => {
  it("records the Worker's own emails and alerts the operator near the email quota", async () => {
    await api.cron();
    expect(api.sql.prepare("SELECT actor, event, recipient, metadata FROM audit_events").all()).toEqual([
      { actor: "system", event: "email_sent", recipient: "ops@mattrax.test", metadata: '{"template":"vendor_renewal_reminder"}' },
    ]);
    expect(api.mails.some((mail) => mail.subject.includes("quota"))).toBe(false);

    // Login codes count too, and stay counted after the cron's cleanup.
    await requestCode("person@example.com");
    const insert = api.sql.prepare(
      "INSERT INTO audit_events (id, occurred_at, actor, event, recipient) VALUES (?, ?, 'server:tl_x', 'email_sent', 'a@example.com')",
    );
    const threshold = EMAIL_DAILY_QUOTA * 0.7;
    // Each cron also sends a renewal reminder while the CSR is pending.
    for (let i = 0; i < threshold - 3; i++) insert.run(`ae_${i}`, api.now());
    api.advance(60 * 60);
    await api.cron();
    expect(api.mails.some((mail) => mail.subject.includes("quota"))).toBe(false);

    insert.run("ae_last", api.now());
    api.advance(60 * 60);
    await api.cron();
    const alert = api.mails.find((mail) => mail.subject.includes("quota"))!;
    expect(alert.to).toBe("ops@mattrax.test");
    expect(alert.text).toContain(`${threshold + 2} emails`);
  });

  it("deletes expired sessions, and login codes once the caps no longer count them", async () => {
    await signIn("person@example.com");
    const count = (table: string) => (api.sql.prepare(`SELECT count(*) AS n FROM ${table}`).get() as { n: number }).n;
    api.advance(DAY / 2);
    await api.cron();
    expect([count("account_sessions"), count("account_login_codes")]).toEqual([1, 1]);
    api.advance(30 * DAY);
    await api.cron();
    expect([count("account_sessions"), count("account_login_codes")]).toEqual([0, 0]);
  });
});
it("only sends people back to Services pages on this origin after login", () => {
  const origin = "https://mattrax.test";
  expect(servicesNextPath("/services/authorize/tl_x?a=1", origin)).toBe("/services/authorize/tl_x?a=1");
  for (const next of [null, "", "/", "https://evil.test/services/x", "//evil.test/services/x", "/\\evil.test/services/x", "javascript:alert(1)", "/services/api/v1/auth/logout"]) {
    expect(servicesNextPath(next, origin)).toBe("/services/account");
  }
});
it("bundles Apple WWDR intermediates that chain to the bundled roots", async () => {
  const { intermediates, roots } = appleTrustStore();
  for (const certificate of intermediates) {
    const issuers = await Promise.all(roots.map((candidate) => issuedBy(certificate, candidate)));
    expect(issuers).toContain(true);
  }
});

it("no longer serves the anonymous APNs signing flow", async () => {
  expect((await api.request("POST", "/services/api/v1/apns/links", {})).status).toBe(404);
  expect((await api.request("GET", "/services/api/health")).status).toBe(404);
});