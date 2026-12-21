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
import { BurstLimit, Mailer, type Mail, ServicesConfig, Vendor, VendorTrust } from "./platform";
import { ServicesRoutes } from "./server";
import { Database, VendorStore } from "./store";
import { renewVendorCertificate, signPushCsr } from "./vendor";
import { issuedBy, parseCertificate } from "./x509";

/** Just enough of D1's API over node:sqlite to run the real migrations and queries. */
function sqliteD1(): D1Database {
  const db = new DatabaseSync(":memory:");
  const migrations = new URL("../../migrations/", import.meta.url);
  for (const file of readdirSync(migrations).filter((name) => name.endsWith(".sql")).sort()) {
    db.exec(readFileSync(new URL(file, migrations), "utf8"));
  }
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

interface Harness {
  now(): number;
  advance(seconds: number): void;
  mails: Mail[];
  burstAllowed: { value: boolean };
  request(method: string, path: string, body?: unknown, raw?: string): Promise<{ status: number; body: any; text: string }>;
  cron(): Promise<void>;
  run<A, E>(effect: Effect.Effect<A, E, VendorStore | Vendor | VendorTrust>): Promise<A>;
}

function harness(): Harness {
  let now = START * 1000;
  const mails: Mail[] = [];
  const burstAllowed = { value: true };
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
    Layer.succeed(Database, sqliteD1()),
    Layer.succeed(ServicesConfig, { publicUrl: "https://mattrax.test", appleTeamId: TEAM_ID, operatorEmail: "ops@mattrax.test" }),
    Layer.succeed(Mailer, { send: (mail) => Effect.sync(() => void mails.push(mail)) }),
    Layer.succeed(BurstLimit, { allow: () => Effect.sync(() => burstAllowed.value) }),
    Layer.succeed(VendorTrust, trust),
    Vendor.layerMemory(vendorKey),
    Layer.succeed(Clock.Clock, clock),
  );
  const { handler } = HttpRouter.toWebHandler(ServicesRoutes.pipe(Layer.provide(services)), { disableLogger: true });
  const cronLayer = VendorStore.layer.pipe(Layer.provideMerge(services));
  const run = <A, E>(effect: Effect.Effect<A, E, any>) =>
    Effect.runPromise(effect.pipe(Effect.provide(cronLayer), Effect.provideService(Clock.Clock, clock)) as Effect.Effect<A, E>);
  return {
    now: () => Math.floor(now / 1000),
    advance: (seconds) => (now += seconds * 1000),
    mails,
    burstAllowed,
    cron: () => run(renewVendorCertificate()),
    run,
    async request(method, path, body, raw) {
      const response = await handler(
        new Request(`https://mattrax.test${path}`, {
          method,
          headers: { "content-type": "application/json", "cf-connecting-ip": "192.0.2.1" },
          body: raw ?? (body === undefined ? undefined : JSON.stringify(body)),
        }),
      );
      const text = await response.text();
      let parsed: unknown = null;
      try {
        parsed = JSON.parse(text);
      } catch {}
      return { status: response.status, body: parsed, text };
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
    const large = await api.request("POST", "/services/vendor/certificate", undefined, JSON.stringify({ token: latestToken(), certificate: "A".repeat(20_000) }));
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