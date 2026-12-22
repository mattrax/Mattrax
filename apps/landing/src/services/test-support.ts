/** Shared test harness: the real routes and migrations over node:sqlite, with fake mail, Stripe and clock. */
import { DatabaseSync } from "node:sqlite";
import { readdirSync, readFileSync } from "node:fs";
import { Clock, Effect, Layer } from "effect";
import { HttpRouter } from "effect/http";
import { assembleCsr, bytesToBase64, vendorCsrInfo } from './apple';
import type { TrustStore } from './apple';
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
import { BurstLimit, KeyAudit, Mailer, ServicesConfig, Vendor, VendorTrust } from "./platform";
import type { KeyAuditEvent, Mail, MailError } from "./platform";
import { dailyCron } from "./cron";
import { finishApiResponse, ServicesRoutes } from "./server";
import { AccountStore, AuditStore, Database, VendorStore } from "./store";
import { LinkStore } from "./link-store";
import { fakeStripe } from './stripe.fake';
import type { FakeStripe } from './stripe.fake';
import { parseCertificate } from "./x509";

/** Just enough of D1's API over node:sqlite to run the real migrations and queries. */
export function migratedDatabase(): DatabaseSync {
  const db = new DatabaseSync(":memory:");
  const migrations = new URL("../../migrations/", import.meta.url);
  for (const file of readdirSync(migrations).filter((name) => name.endsWith(".sql")).sort()) {
    db.exec(readFileSync(new URL(file, migrations), "utf8"));
  }
  return db;
}

export function sqliteD1(db: DatabaseSync): D1Database {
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
  // SAFETY: node:sqlite implements the subset of D1 the services use.
  const asD1Database = (db: unknown): D1Database => db as D1Database;
  return asD1Database({ prepare: (sql: string) => statement(sql, []), batch });
}

export const DAY = 24 * 60 * 60;
export const WEBHOOK_SECRET = "whsec_test";

/** A generated ML-DSA-65 platform key, configured as `platform:1` in tests. */
export const platformKeyPair = (await crypto.subtle.generateKey({ name: "ML-DSA-65" }, true, ["sign", "verify"])) as CryptoKeyPair;
export const platformPublicKey = new Uint8Array(
  await crypto.subtle.exportKey("raw-public" as "raw", platformKeyPair.publicKey),
);
export const platformKey = {
  keyId: "platform:1",
  privateKey: platformKeyPair.privateKey,
  raw: platformPublicKey,
  base64: bytesToBase64(platformPublicKey),
};

export const TEST_CONFIG = {
  publicUrl: "https://mattrax.test",
  appleTeamId: "TEAM123456",
  operatorEmail: "ops@mattrax.test",
  vendorKeyArn: "arn:aws:kms:us-east-1:123456789012:key/test",
  stripePriceSelfHosted: "price_self_hosted",
  stripePriceCloudDevice: "price_cloud_device",
  platformKeys: JSON.stringify({ [platformKey.keyId]: platformKey.base64 }),
  stripeWebhookSecret: WEBHOOK_SECRET,
};
export const TEAM_ID = "TEAM123456";
export const START = Date.UTC(2026, 11, 21) / 1000;
export const rsa = { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" };

export const rsaKey = async (bits = 2048) =>
  (await crypto.subtle.generateKey({ ...rsa, modulusLength: bits, publicExponent: new Uint8Array([1, 0, 1]) }, true, [
    "sign",
    "verify",
  ]));
export const p384Key = async () =>
  (await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-384" }, true, ["sign", "verify"]));
export const spkiOf = async (key: CryptoKey) => new Uint8Array(await crypto.subtle.exportKey("spki", key));

export const name = (...attributes: [string, string][]) =>
  encodeSequence(...attributes.map(([type, value]) => encodeSet(encodeSequence(encodeOid(type), encodeUtf8(value)))));
export const CN = "2.5.4.3";
export const OU = "2.5.4.11";
export const O = "2.5.4.10";

export function utcTime(seconds: number) {
  const iso = new Date(seconds * 1000).toISOString();
  const text = `${iso.slice(2, 4)}${iso.slice(5, 7)}${iso.slice(8, 10)}${iso.slice(11, 13)}${iso.slice(14, 16)}${iso.slice(17, 19)}Z`;
  return encode(0x17, new TextEncoder().encode(text));
}

/** ECDSA in WebCrypto is `r || s`; X.509 wants `SEQUENCE { r, s }`. */
export function ecdsaDer(raw: Uint8Array) {
  const integer = (bytes: Uint8Array) => {
    let start = 0;
    while (start < bytes.length - 1 && bytes[start] === 0) start++;
    const trimmed = bytes.subarray(start);
    return encode(0x02, trimmed[0] & 0x80 ? concat(new Uint8Array([0]), trimmed) : concat(trimmed));
  };
  const half = raw.length / 2;
  return encodeSequence(integer(raw.subarray(0, half)), integer(raw.subarray(half)));
}

export interface Issuer {
  readonly key: CryptoKey;
  readonly name: Uint8Array<ArrayBuffer>;
}

export async function issue(options: {
  issuer: Issuer;
  subject: Uint8Array<ArrayBuffer>;
  spki: Uint8Array<ArrayBuffer>;
  notBefore: number;
  notAfter: number;
  ca?: boolean;
  extensions?: readonly Uint8Array<ArrayBuffer>[];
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
    encode(0xa3, encodeSequence(basicConstraints, ...(options.extensions ?? []))),
  );
  const raw = new Uint8Array(
    await crypto.subtle.sign(ecdsa ? { name: "ECDSA", hash: "SHA-384" } : rsa.name, options.issuer.key, tbs),
  );
  return encodeSequence(tbs, algorithm, encodeBitString(ecdsa ? ecdsaDer(raw) : raw));
}

// An RSA root and an ECDSA P-384 intermediate, like Apple Root CA and WWDR G6's mix.
export const vendorKey = await rsaKey();
export const rootKey = await rsaKey();
export const root: Issuer = { key: rootKey.privateKey, name: name([CN, "Test Root CA"]) };
export const intermediateKey = await p384Key();
export const intermediate: Issuer = { key: intermediateKey.privateKey, name: name([CN, "Test WWDR"], [OU, "G6"]) };
export const trust: TrustStore = {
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

export interface VendorCertificateOptions {
  issuer?: Issuer;
  subject?: Uint8Array<ArrayBuffer>;
  spki?: Uint8Array<ArrayBuffer>;
  notBefore?: number;
  notAfter?: number;
  /** Defaults to true: include Apple's MDM vendor extension. */
  mdmExtension?: boolean;
}

/** Apple's MDM vendor extension, as a real certificate carries it: OID 1.2.840.113635.100.4.12 with a NULL value. */
export const mdmVendorExtension = () =>
  encodeSequence(encodeOid("1.2.840.113635.100.4.12"), encode(0x04, encodeNull()));

export const vendorSubject = (teamId = TEAM_ID, commonName = "MDM Vendor: Mattrax") => name([CN, commonName], [OU, teamId], [O, "Mattrax"]);

export async function vendorCertificate(now: number, options: VendorCertificateOptions = {}) {
  return issue({
    issuer: options.issuer ?? intermediate,
    subject: options.subject ?? vendorSubject(),
    spki: options.spki ?? (await spkiOf(vendorKey.publicKey)),
    notBefore: options.notBefore ?? now - DAY,
    notAfter: options.notAfter ?? now + 365 * DAY,
    extensions: options.mdmExtension === false ? [] : [mdmVendorExtension()],
  });
}

export async function makeCsr(bits = 2048) {
  const key = await rsaKey(bits);
  const info = vendorCsrInfo(await spkiOf(key.publicKey));
  return assembleCsr(info, new Uint8Array(await crypto.subtle.sign(rsa.name, key.privateKey, info)));
}

export interface RequestOptions {
  raw?: string;
  /** Defaults to 192.0.2.1. */
  ip?: string;
  /** Defaults to the Services origin; null sends none. */
  origin?: string | null;
  cookie?: string;
  headers?: Record<string, string>;
}

export interface Harness {
  now(): number;
  advance(seconds: number): void;
  mails: Mail[];
  /** Set `fail` to make the mailer fail. */
  mailer: { fail: ((mail: Mail) => Effect.Effect<string | null, MailError>) | null };
  /** Events the fake CloudTrail lookup returns for the vendor key. */
  keyAudit: { events: KeyAuditEvent[] };
  burstAllowed: { value: boolean };
  sql: DatabaseSync;
  stripe: FakeStripe;
  request(
    method: string,
    path: string,
    body?: unknown,
    options?: RequestOptions,
  ): Promise<{ status: number; body: any; text: string; headers: Headers }>;
  cron(): Promise<void>;
  run<A, E>(effect: Effect.Effect<A, E, any>): Promise<A>;
}

export function harness(): Harness {
  let now = START * 1000;
  const mails: Mail[] = [];
  const mailer: Harness["mailer"] = { fail: null };
  const keyAudit: Harness["keyAudit"] = { events: [] };
  const burstAllowed = { value: true };
  const sql = migratedDatabase();
  const stripe = fakeStripe(() => Math.floor(now / 1000));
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
    Layer.succeed(ServicesConfig, TEST_CONFIG),
    Layer.succeed(Mailer, { send: (mail) => (mailer.fail ? mailer.fail(mail) : Effect.sync(() => (mails.push(mail), `msg_${mails.length}`))) }),
    Layer.succeed(KeyAudit, { lookup: () => Effect.sync(() => keyAudit.events) }),
    stripe.layer,
    Layer.succeed(BurstLimit, { allow: () => Effect.sync(() => burstAllowed.value) }),
    Layer.succeed(VendorTrust, trust),
    Vendor.layerMemory(vendorKey),
    Layer.succeed(Clock.Clock, clock),
  );
  const { handler } = HttpRouter.toWebHandler(ServicesRoutes.pipe(Layer.provide(services)), { disableLogger: true });
  const cronLayer = Layer.mergeAll(VendorStore.layer, AccountStore.layer, AuditStore.layer, LinkStore.layer).pipe(
    Layer.provideMerge(services),
  );
  const run = <A, E>(effect: Effect.Effect<A, E, any>) =>
    Effect.runPromise(effect.pipe(Effect.provide(cronLayer), Effect.provideService(Clock.Clock, clock)) as Effect.Effect<A, E>);
  return {
    now: () => Math.floor(now / 1000),
    advance: (seconds) => (now += seconds * 1000),
    mails,
    mailer,
    keyAudit,
    burstAllowed,
    sql,
    stripe,
    cron: () => run(dailyCron()),
    run,
    async request(method, path, body, options = {}) {
      const headers = new Headers({ "content-type": "application/json", "cf-connecting-ip": options.ip ?? "192.0.2.1" });
      const origin = options.origin === undefined ? "https://mattrax.test" : options.origin;
      if (origin !== null) headers.set("origin", origin);
      if (options.cookie) headers.set("cookie", options.cookie);
      for (const [key, value] of Object.entries(options.headers ?? {})) headers.set(key, value);
      const response = await finishApiResponse(
        await handler(
          new Request(`https://mattrax.test${path}`, {
            method,
            headers,
            body: options.raw ?? (body === undefined ? undefined : JSON.stringify(body)),
          }),
        ),
      );
      const text = await response.text();
      let parsed: unknown = null;
      try {
        parsed = JSON.parse(text);
      } catch {
        // Non-JSON responses leave the body null.
      }
      return { status: response.status, body: parsed, text, headers: response.headers };
    },
  };
}

