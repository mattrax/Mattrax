import { Effect, Layer } from "effect";
import type { Clock } from "effect";
import Stripe from "stripe";
import { createServicesApp } from "../src/services/app";
import type { ServicesApp } from "../src/services/app";
import { DAY, HOUR } from "../src/services/common";
import { Connections } from "../src/services/connections";
import type { RequestOutcome } from "../src/services/connections";
import type { Handled } from "../src/services/connection";
import { BurstLimit, Entropy, KeyAudit, Mailer, OriginProbe, ServicesConfig, Vendor, VendorTrust } from "../src/services/platform";
import type { CloudRequest } from "../src/services/protocol";
import { StripeClient } from "../src/services/stripe";
import { Database } from "../src/services/store";
import { migratedDatabase, sqliteD1 } from "../src/services/test-d1";
import { FakeStripe, isLiveStatus } from "./fake-stripe";

type JsonValue = string | number | boolean | null | JsonValue[] | { [key: string]: JsonValue };
type JsonObject = { [key: string]: JsonValue };

export const PUBLIC_URL = "https://mattrax.app";
const START = Date.UTC(2027, 0, 20, 9, 0, 0) / 1000;
const WEBHOOK_SECRET = "whsec_services_model";
const FREE_DEVICES = 5;
const CLAIM_TTL = DAY;
const UNKNOWN_CODE = "ZZZZ-ZZZZ-ZZZZ";
const CONNECTED_WITHIN = 120;
const AUTHORIZE_TYP = "mattrax-authorize+jwt";
const IP = "203.0.113.7";

export const USERS = ["alice", "bob", "carol"] as const;
export type UserName = (typeof USERS)[number];
const EMAILS: Record<UserName, string> = { alice: "alice@acme.test", bob: "Bob@acme.test", carol: "carol@contoso.test" };

const CONTOSO = "https://mdm.contoso.test";
const FABRIKAM = "https://mdm.fabrikam.test";
const CLOUD = "https://manage.mattrax.test";
export const ORIGINS = [CONTOSO, FABRIKAM, CLOUD] as const;

export const SERVERS = [
  { name: "Contoso", origin: CONTOSO, hosted: false, keyId: `sha256:${"1".repeat(64)}` },
  { name: "Squatter", origin: CONTOSO, hosted: false, keyId: `sha256:${"2".repeat(64)}` },
  { name: "Fabrikam", origin: FABRIKAM, hosted: false, keyId: `sha256:${"3".repeat(64)}` },
  { name: "Cloud", origin: CLOUD, hosted: true, keyId: `sha256:${"4".repeat(64)}` },
] as const;
const HOSTED_KEYS = SERVERS.flatMap((server) => (server.hosted ? [server.keyId] : []));
export const TENANT_SLOTS = ["A0", "B1"] as const;
const tenantId = (server: number, slot: number) => `tnt_01JH6Z3Q8YV7M2K4D9R5T0W${"CDEF"[server]}${TENANT_SLOTS[slot]}`;
const NEW_TENANT = "tnt_01JH6Z3Q8YV7M2K4D9R5T0WZZ0";

type Kind = "subject" | "email" | "email_domain";
interface Entry {
  readonly kind: Kind;
  readonly value: (users: Record<UserName, string>) => string;
  readonly permissions: readonly string[];
}

const ACCESS: readonly Entry[] = [
  { kind: "subject", value: (users) => users.alice, permissions: ["billing:manage", "tenants:write"] },
  { kind: "email", value: () => "bob@ACME.test", permissions: ["billing:manage"] },
  { kind: "email_domain", value: () => "acme.test", permissions: ["devices:self-enroll"] },
  { kind: "email_domain", value: () => "Contoso.test", permissions: ["tenants:write"] },
  { kind: "subject", value: (users) => users.carol, permissions: ["billing:manage"] },
];
export const ACCESS_MASKS = 1 << ACCESS.length;

export const DEVICE_COUNTS = [0, 4, 5, 6, 9] as const;
export const ADVANCE = [90, HOUR, DAY + HOUR, 31 * DAY] as const;
export const SUBSCRIPTION_STATUSES = ["active", "past_due", "unpaid", "canceled"] as const;
export type TenantState = "absent" | "live" | "deleted";

export type Action =
  | { readonly kind: "connect"; readonly server: number }
  | { readonly kind: "disconnect"; readonly server: number }
  | { readonly kind: "setTenant"; readonly server: number; readonly slot: number; readonly state: TenantState }
  | { readonly kind: "setAccess"; readonly server: number; readonly slot: number; readonly mask: number }
  | { readonly kind: "publish"; readonly server: number }
  | { readonly kind: "setDevices"; readonly server: number; readonly slot: number; readonly devices: number }
  | { readonly kind: "authorizeMode"; readonly server: number; readonly mode: "answer" | "timeout" }
  | { readonly kind: "reachable"; readonly server: number; readonly on: boolean }
  | { readonly kind: "ping"; readonly server: number }
  | { readonly kind: "claim"; readonly user: UserName; readonly server: number }
  | { readonly kind: "grant"; readonly user: UserName; readonly origin: number }
  | { readonly kind: "list"; readonly user: UserName }
  | { readonly kind: "detail"; readonly user: UserName; readonly server: number; readonly slot: number }
  | { readonly kind: "billing"; readonly user: UserName; readonly server: number; readonly slot: number }
  | { readonly kind: "checkout"; readonly checkout: number; readonly pay: boolean }
  | { readonly kind: "webhook"; readonly event: string; readonly mode: "deliver" | "duplicate" | "drop" }
  | { readonly kind: "subscriptionStatus"; readonly subscription: string; readonly status: (typeof SUBSCRIPTION_STATUSES)[number] }
  | { readonly kind: "stripeOutage"; readonly on: boolean }
  | { readonly kind: "advance"; readonly seconds: number }
  | { readonly kind: "cron" };

export interface WeightedAction {
  readonly action: Action;
  readonly weight: number;
}

export class ModelViolation extends Error {
  constructor(
    readonly property: string,
    message: string,
  ) {
    super(`${property}: ${message}`);
  }
}

const fail = (property: string, message: string): never => {
  throw new ModelViolation(property, message);
};

const check = (condition: boolean, property: string, message: () => string) => {
  if (!condition) fail(property, message());
};

const seededRandom = (seed: number) => {
  let state = seed >>> 0 || 0x9e_37_79_b9;
  return () => {
    state = (state + 0x6d_2b_79_f5) >>> 0;
    let value = state;
    value = Math.imul(value ^ (value >>> 15), value | 1);
    value ^= value + Math.imul(value ^ (value >>> 7), value | 61);
    return ((value ^ (value >>> 14)) >>> 0) / 4_294_967_296;
  };
};

let vendorKey: Promise<CryptoKeyPair> | undefined;
const loadVendorKey = () =>
  (vendorKey ??= crypto.subtle.generateKey(
    { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256", modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]) },
    true,
    ["sign", "verify"],
  ));

interface SentMail {
  readonly to: string;
  readonly text: string;
}

interface Reply {
  readonly status: number;
  readonly body: JsonObject | JsonValue[] | null;
}

interface TenantModel {
  readonly id: string;
  readonly name: string;
  deleted: boolean;
  mask: number;
}

interface PublishedTenant {
  readonly id: string;
  readonly name: string;
  readonly deleted: boolean;
  readonly mask: number;
}

interface ServerModel {
  readonly index: number;
  readonly keyId: string;
  readonly origin: string;
  readonly hosted: boolean;
  connected: boolean;
  introduced: boolean;
  readonly tenants: (TenantModel | null)[];
  readonly states: TenantState[];
  published: PublishedTenant[] | null;
  readonly seen: Set<string>;
  readonly limits: Map<string, { readonly limit: number | null; readonly version: number }>;
  readonly devices: Map<string, number>;
  authorize: "answer" | "timeout";
  claim: { code: string; expiresAt: number } | null;
  owner: UserName | null;
  reachable: boolean;
  confirmed: boolean;
  lastSeen: number;
}

interface CheckoutModel {
  readonly session: string;
  state: "open" | "paid" | "abandoned";
}

interface BillingRow {
  readonly server_key: string;
  readonly tenant_id: string;
  readonly stripe_customer_id: string | null;
  readonly stripe_subscription_id: string | null;
  readonly subscription_status: string | null;
}

const parseJson = (text: string): JsonObject | JsonValue[] | null => {
  try {
    const value: unknown = JSON.parse(text);
    return typeof value === "object" && value !== null ? (value as JsonObject | JsonValue[]) : null;
  } catch {
    return null;
  }
};

const objectOf = (value: Reply["body"]): JsonObject => (value !== null && !Array.isArray(value) ? value : {});
const date = (seconds: number) => new Date(seconds * 1000).toISOString().slice(0, 10);
const referenceFor = (server: ServerModel, tenant: string) => `${server.keyId}/${tenant}`;
const everPublished = (server: ServerModel, tenant: string) => server.seen.has(tenant);
const sorted = (values: Iterable<string>) => [...values].sort();

const decodeJwtPart = (token: string, index: number): JsonObject => {
  const part = token.split(".")[index] ?? "";
  return objectOf(parseJson(Buffer.from(part, "base64url").toString("utf8")));
};

const decodeJwt = (token: string) => decodeJwtPart(token, 1);

const asciiLower = (value: string) => value.replaceAll(/[A-Z]/g, (letter) => letter.toLowerCase());

export class ServicesWorld {
  now = START;
  readonly labels = new Set<string>();
  readonly mail: SentMail[] = [];
  readonly checkouts: CheckoutModel[] = [];
  readonly servers: ServerModel[] = SERVERS.map((server, index) => ({
    index,
    keyId: server.keyId,
    origin: server.origin,
    hosted: server.hosted,
    connected: false,
    introduced: false,
    tenants: TENANT_SLOTS.map(() => null),
    states: TENANT_SLOTS.map(() => "absent"),
    published: null,
    seen: new Set(),
    limits: new Map(),
    devices: new Map(),
    authorize: "answer",
    claim: null,
    owner: null,
    reachable: true,
    confirmed: false,
    lastSeen: START,
  }));
  readonly users = {} as Record<UserName, string>;
  private readonly violations: string[] = [];
  private readonly answered: { readonly user: string; readonly reference: string; readonly allowed: boolean }[] = [];
  private readonly cookies = new Map<UserName, Map<string, string>>();
  private readonly pending: Promise<unknown>[] = [];
  private app: ServicesApp | null = null;

  private constructor(
    readonly db: ReturnType<typeof migratedDatabase>,
    readonly stripe: FakeStripe,
    private readonly webhookSigner: Stripe,
  ) {}

  static async open(seed: number): Promise<ServicesWorld> {
    const key = await loadVendorKey();
    const db = migratedDatabase();
    const random = seededRandom(seed);
    const schedule = seededRandom(seed ^ 0x5b_d1_e9_95);
    const roundTrip = async () => {
      for (let turns = Math.floor(schedule() * 4); turns > 0; turns -= 1) {
        await new Promise<void>((resolve) => {
          setImmediate(resolve);
        });
      }
    };
    let world: ServicesWorld | null = null;
    const now = () => world?.now ?? START;
    const fake = new FakeStripe(now);
    world = new ServicesWorld(db, fake, new Stripe("sk_test_signer"));
    const self = world;
    const clock: Clock.Clock = {
      currentTimeMillisUnsafe: () => now() * 1000,
      currentTimeMillis: Effect.sync(() => now() * 1000),
      currentTimeNanosUnsafe: () => BigInt(now()) * 1_000_000_000n,
      currentTimeNanos: Effect.sync(() => BigInt(now()) * 1_000_000_000n),
      monotonicTimeNanosUnsafe: () => BigInt(now()) * 1_000_000_000n,
      monotonicTimeNanos: Effect.sync(() => BigInt(now()) * 1_000_000_000n),
      sleep: () => Effect.void,
    };
    const ses: AwsCredentialBinding = {
      handle: () => Promise.reject(new Error("The model's SES stand-in only takes fetch.")),
      fetch: async (_url, init) => {
        const body = JSON.parse(String(init?.body)) as {
          Destination: { ToAddresses: string[] };
          Content: { Simple: { Body: { Text: { Data: string } } } };
        };
        self.mail.push({ to: body.Destination.ToAddresses[0] ?? "", text: body.Content.Simple.Body.Text.Data });
        return Response.json({ MessageId: `ses-${self.mail.length}` });
      },
    };
    const stripe = new Stripe("sk_test_services_model", { httpClient: Stripe.createFetchHttpClient(fake.fetch) });
    world.app = createServicesApp({
      infrastructure: Layer.mergeAll(
        Layer.succeed(Database, sqliteD1(db, { roundTrip })),
        Layer.succeed(ServicesConfig, {
          publicUrl: PUBLIC_URL,
          appleTeamId: "TEAM123456",
          operatorEmail: "ops@mattrax.app",
          vendorKeyArn: "in-memory",
          hostedServerKeys: HOSTED_KEYS,
          stripeWebhookSecret: WEBHOOK_SECRET,
        }),
        Layer.succeed(Entropy, { bytes: (length: number) => Uint8Array.from({ length }, () => Math.floor(random() * 256)) }),
        Layer.succeed(StripeClient, stripe),
        Connections.layer((keyId) => ({ request: async (request) => self.receive(keyId, request) })),
        Mailer.layerSes(ses),
        Vendor.layerMemory(key),
        KeyAudit.layerNone,
        VendorTrust.layerApple,
        Layer.succeed(BurstLimit, { allow: () => Effect.succeed(true) }),
        Layer.succeed(OriginProbe, { keyIdAt: (origin: string) => Effect.sync(() => self.health(origin)) }),
      ),
      authDatabase: db,
      publicUrl: PUBLIC_URL,
      secret: "services-model-secret-0123456789abcdef",
      rateLimit: async () => true,
      waitUntil: (promise) => {
        self.pending.push(promise);
      },
      clock,
      quiet: true,
    });
    for (const user of USERS) await world.signIn(user);
    return world;
  }

  close() {
    this.db.close();
  }

  private get services(): ServicesApp {
    return this.app ?? fail("setup", "the app is not built");
  }

  private async settle() {
    while (this.pending.length > 0) await Promise.allSettled(this.pending.splice(0));
  }

  private account(user: UserName) {
    return { id: this.users[user], email: EMAILS[user].toLowerCase() };
  }

  private realServer(origin: string) {
    return this.servers.find((server) => server.origin === origin) ?? fail("setup", `no server at ${origin}`);
  }

  private health(origin: string): string | null {
    const real = this.realServer(origin);
    return real.reachable ? real.keyId : null;
  }

  private permissions(mask: number, user: UserName, confirmed = true): string[] {
    const account = this.account(user);
    const domain = account.email.split("@")[1] ?? "";
    const granted = new Set<string>();
    ACCESS.forEach((entry, index) => {
      if ((mask & (1 << index)) === 0) return;
      const value = entry.value(this.users);
      const matches =
        (entry.kind === "subject" && value === account.id) ||
        (entry.kind === "email" && asciiLower(value) === account.email) ||
        (confirmed && entry.kind === "email_domain" && asciiLower(value) === domain);
      if (matches) entry.permissions.forEach((permission) => granted.add(permission));
    });
    return sorted(granted);
  }

  private entries(mask: number) {
    return ACCESS.flatMap((entry, index) => ((mask & (1 << index)) === 0 ? [] : [{ kind: entry.kind, value: entry.value(this.users), permissions: entry.permissions }]));
  }

  private accessBody(mask: number): JsonObject[] {
    return this.entries(mask).map((entry) => ({ [entry.kind]: entry.value, permissions: [...entry.permissions] }));
  }

  private server(index: number) {
    return this.servers[index] ?? fail("setup", `no server ${index}`);
  }

  private cookieHeader(user: UserName) {
    return [...(this.cookies.get(user) ?? new Map<string, string>())].map(([name, value]) => `${name}=${value}`).join("; ");
  }

  private async call(path: string, options: { method?: string; user?: UserName; body?: unknown } = {}): Promise<Reply> {
    const method = options.method ?? "GET";
    const headers = new Headers({ "cf-connecting-ip": IP });
    if (options.user) {
      const cookie = this.cookieHeader(options.user);
      if (cookie) headers.set("cookie", cookie);
    }
    if (options.body !== undefined) headers.set("content-type", "application/json");
    if (method !== "GET") headers.set("origin", PUBLIC_URL);
    const response = await this.services.handle(
      new Request(`${PUBLIC_URL}${path}`, {
        method,
        headers,
        redirect: "manual",
        ...(options.body === undefined ? null : { body: JSON.stringify(options.body) }),
      }),
    );
    if (options.user) {
      const jar = this.cookies.get(options.user) ?? new Map<string, string>();
      for (const cookie of response.headers.getSetCookie()) {
        const [pair] = cookie.split(";");
        const index = pair?.indexOf("=") ?? -1;
        if (pair && index > 0) jar.set(pair.slice(0, index), pair.slice(index + 1));
      }
      this.cookies.set(options.user, jar);
    }
    return this.reply(response);
  }

  private async reply(response: Response, unreachableAllowed = false): Promise<Reply> {
    await this.settle();
    const text = await response.text();
    const body = parseJson(text);
    const unreachable = unreachableAllowed && response.status === 503 && text.includes("couldn't reach your server");
    check(response.status < 500 || this.stripe.outage || unreachable, "no-5xx-without-cause", () => `${response.status} ${text.slice(0, 300)}`);
    return { status: response.status, body };
  }

  async signIn(user: UserName) {
    const email = EMAILS[user];
    const sent = await this.call("/services/auth/email-otp/send-verification-otp", { method: "POST", body: { email, type: "sign-in" } });
    check(sent.status === 200, "sign-in", () => `sending ${user}'s code returned ${JSON.stringify(sent)}`);
    const message = this.mail.findLast((mail) => mail.to.toLowerCase() === email.toLowerCase());
    const otp = message ? /\b(\d{8})\b/.exec(message.text)?.[1] : undefined;
    check(otp !== undefined, "sign-in", () => `no sign-in code reached ${email}`);
    const signedIn = await this.call("/services/auth/sign-in/email-otp", { method: "POST", user, body: { email, otp } });
    check(signedIn.status === 200, "sign-in", () => `signing ${user} in returned ${JSON.stringify(signedIn)}`);
    const row = this.db.prepare("SELECT id, emailVerified FROM user WHERE email = ?1").get(email.toLowerCase()) as { id: string; emailVerified: number } | undefined;
    check(row?.emailVerified === 1, "sign-in", () => `${user}'s email is not verified after an email code`);
    this.users[user] = row?.id ?? "";
  }

  private receive(keyId: string, request: CloudRequest): RequestOutcome {
    const server = this.servers.find((candidate) => candidate.keyId === keyId);
    if (!server?.connected) return { error: { code: "not_connected", message: "The server is not connected." } };
    switch (request.type) {
      case "set_limit": {
        if (!server.hosted) this.violations.push(`self-hosted ${keyId} received set_limit ${JSON.stringify(request.body)}`);
        this.storeLimit(server, request.body);
        return { ok: {} };
      }
      case "usage": {
        const tenants = server.tenants.flatMap((tenant) =>
          tenant && !tenant.deleted ? [{ tenant_id: tenant.id, active_devices: server.devices.get(tenant.id) ?? 0 }] : [],
        );
        return { ok: { tenants } };
      }
      case "authorize": {
        if (server.authorize === "timeout") return { error: { code: "timeout", message: "The server did not answer in time." } };
        const claims = decodeJwt(request.body.id_token);
        const header = decodeJwtPart(request.body.id_token, 0);
        if (header.typ !== AUTHORIZE_TYP) this.violations.push(`authorize carried a token of type ${String(header.typ)}`);
        const user = USERS.find((name) => this.users[name] === claims.sub);
        if (claims.aud !== server.origin || claims.iss !== PUBLIC_URL || !user) {
          this.violations.push(`authorize carried an ID token for ${String(claims.aud)} / ${String(claims.sub)}`);
          return { ok: { allowed: false } };
        }
        if (request.body.permission !== "billing:manage") this.violations.push(`authorize asked for ${request.body.permission}`);
        const tenant = server.tenants.find((candidate) => candidate?.id === request.body.tenant_id);
        const allowed = !!tenant && !tenant.deleted && this.permissions(tenant.mask, user).includes("billing:manage");
        this.answered.push({ user: this.users[user], reference: referenceFor(server, request.body.tenant_id), allowed });
        return { ok: { allowed } };
      }
    }
  }

  private deliver(server: ServerModel, handled: Handled) {
    for (const followUp of handled.followUps) {
      const outcome = this.receive(server.keyId, followUp);
      check("ok" in outcome, "follow-ups-reach-the-server", () => JSON.stringify(outcome));
    }
  }

  private storeLimit(server: ServerModel, limit: { readonly tenant_id: string; readonly limit: number | null; readonly version: number }) {
    const stored = server.limits.get(limit.tenant_id);
    if (stored && stored.version >= limit.version) {
      if (stored.version === limit.version && stored.limit !== limit.limit) this.violations.push(`limit version ${limit.version} of ${limit.tenant_id} carried two limits`);
      if (stored.version > limit.version) this.labels.add("stale-limit-ignored");
      return;
    }
    server.limits.set(limit.tenant_id, { limit: limit.limit, version: limit.version });
  }

  private async send(server: ServerModel, type: string, body: unknown) {
    const handled = await this.services.server.handle(server.keyId, type, body, { reserveApns: async () => true, ip: IP });
    if (handled.after) await handled.after();
    await this.settle();
    check("ok" in handled.reply, `${type}-accepted`, () => JSON.stringify(handled.reply));
    return handled;
  }

  choices(): WeightedAction[] {
    const out: WeightedAction[] = [];
    const add = (action: Action, weight = 1) => out.push({ action, weight });
    this.servers.forEach((server, index) => {
      if (server.connected) {
        add({ kind: "disconnect", server: index }, index === 1 ? 2 : 1);
        add({ kind: "publish", server: index }, 3);
        add({ kind: "authorizeMode", server: index, mode: server.authorize === "answer" ? "timeout" : "answer" });
        add({ kind: "ping", server: index }, 2);
      } else {
        add({ kind: "connect", server: index }, index === 1 ? 1 : server.hosted ? 10 : 4);
      }
      TENANT_SLOTS.forEach((_, slot) => {
        const state = server.states[slot];
        for (const next of ["absent", "live", "deleted"] as const) if (next !== state) add({ kind: "setTenant", server: index, slot, state: next }, next === "live" ? (server.hosted ? 6 : 3) : 1);
        if (state !== "absent") {
          const mask = server.tenants[slot]?.mask ?? 0;
          ACCESS.forEach((entry, bit) => add({ kind: "setAccess", server: index, slot, mask: mask ^ (1 << bit) }, server.hosted && entry.permissions.includes("billing:manage") ? 3 : 1));
          if (server.hosted) {
            DEVICE_COUNTS.forEach((devices) => add({ kind: "setDevices", server: index, slot, devices }));
            for (const user of USERS) add({ kind: "billing", user, server: index, slot }, 5);
          }
        }
        if (slot === 0) for (const user of USERS) add({ kind: "detail", user, server: index, slot });
      });
      if (!server.hosted) for (const user of USERS) add({ kind: "claim", user, server: index }, server.claim ? 2 : 1);
      if (this.realServer(server.origin) === server) add({ kind: "reachable", server: index, on: !server.reachable }, server.reachable ? 1 : 3);
    });
    for (const user of USERS) {
      add({ kind: "list", user }, 2);
      ORIGINS.forEach((_, origin) => add({ kind: "grant", user, origin }));
    }
    this.checkouts.forEach((checkout, index) => {
      if (checkout.state !== "open") return;
      add({ kind: "checkout", checkout: index, pay: true }, 12);
      add({ kind: "checkout", checkout: index, pay: false });
    });
    for (const event of this.stripe.events) {
      add({ kind: "webhook", event: event.id, mode: "deliver" }, 10);
      add({ kind: "webhook", event: event.id, mode: "duplicate" }, 2);
      add({ kind: "webhook", event: event.id, mode: "drop" });
    }
    for (const subscription of this.stripe.subscriptions.values()) {
      if (subscription.status === "canceled") continue;
      for (const status of SUBSCRIPTION_STATUSES) if (status !== subscription.status) add({ kind: "subscriptionStatus", subscription: subscription.id, status }, 2);
    }
    add({ kind: "stripeOutage", on: !this.stripe.outage }, this.stripe.outage ? 4 : 1);
    for (const seconds of ADVANCE) add({ kind: "advance", seconds });
    add({ kind: "cron" }, 4);
    return out;
  }

  async apply(action: Action): Promise<void> {
    switch (action.kind) {
      case "connect":
        return this.connect(this.server(action.server));
      case "disconnect":
        return this.disconnect(this.server(action.server));
      case "setTenant":
        return this.setTenant(this.server(action.server), action.slot, action.state);
      case "setAccess": {
        const tenant = this.server(action.server).tenants[action.slot];
        if (tenant) tenant.mask = action.mask & (ACCESS_MASKS - 1);
        return;
      }
      case "publish":
        return this.publish(this.server(action.server));
      case "setDevices": {
        const server = this.server(action.server);
        server.devices.set(tenantId(server.index, action.slot), action.devices);
        return;
      }
      case "authorizeMode":
        this.server(action.server).authorize = action.mode;
        return;
      case "reachable":
        this.server(action.server).reachable = action.on;
        return;
      case "ping":
        return this.ping(this.server(action.server));
      case "claim":
        return this.claim(action.user, this.server(action.server));
      case "grant":
        return this.grant(action.user, ORIGINS[action.origin] ?? fail("grant", `no origin ${action.origin}`));
      case "list":
        return this.list(action.user);
      case "detail":
        return this.detail(action.user, this.server(action.server), tenantId(action.server, action.slot));
      case "billing":
        return this.billing(action.user, this.server(action.server), tenantId(action.server, action.slot));
      case "checkout":
        return this.checkout(action.checkout, action.pay);
      case "webhook":
        return this.webhook(action.event, action.mode);
      case "subscriptionStatus":
        this.stripe.setStatus(action.subscription, action.status);
        return;
      case "stripeOutage":
        this.stripe.outage = action.on;
        if (action.on) this.labels.add("stripe-outage");
        return;
      case "advance":
        this.now += action.seconds;
        this.stripe.tick();
        return;
      case "cron":
        return this.cron();
    }
  }

  private setTenant(server: ServerModel, slot: number, state: TenantState) {
    server.states[slot] = state;
    const current = server.tenants[slot];
    if (state === "absent") {
      server.tenants[slot] = null;
      return;
    }
    if (current) {
      current.deleted = state === "deleted";
      return;
    }
    server.tenants[slot] = { id: tenantId(server.index, slot), name: `${SERVERS[server.index]?.name} ${TENANT_SLOTS[slot]}`, deleted: state === "deleted", mask: 0 };
  }

  private expectedLimit(server: ServerModel, tenant: string) {
    return server.hosted && !this.liveInD1(server, tenant) ? FREE_DEVICES : null;
  }

  private probe(server: ServerModel) {
    server.confirmed = this.health(server.origin) === server.keyId;
    this.labels.add(server.confirmed ? "origin-confirmed" : "origin-unconfirmed");
  }

  private async connect(server: ServerModel) {
    const allowed = await this.services.server.connected(server.keyId, `public-${server.index}`, IP);
    await this.settle();
    check(allowed, "connect-accepted", () => server.keyId);
    server.connected = true;
    server.lastSeen = this.now;
    if (server.introduced) this.labels.add("reconnected");
    server.introduced = true;
    const handled = await this.send(server, "hello", { origin: server.origin, version: "1.0.0" });
    this.probe(server);
    const reply = "ok" in handled.reply ? (handled.reply.ok as JsonObject) : {};
    check(reply.hosted === server.hosted, "hello-hosted", () => JSON.stringify(reply));
    check(reply.claimed === (server.owner !== null), "hello-claimed", () => `${server.owner} ${JSON.stringify(reply)}`);
    const byTenant = (a: { tenant_id: string }, b: { tenant_id: string }) => a.tenant_id.localeCompare(b.tenant_id);
    const expectedLimits = server.hosted
      ? (server.published ?? [])
          .filter((tenant) => !tenant.deleted)
          .map((tenant) => ({ tenant_id: tenant.id, limit: this.expectedLimit(server, tenant.id), version: this.limitVersion(server, tenant.id) }))
      : [];
    const limits = (reply.limits as { tenant_id: string; limit: number | null; version: number }[] | undefined) ?? [];
    check(
      JSON.stringify([...limits].sort(byTenant)) === JSON.stringify(expectedLimits.sort(byTenant)),
      "hello-limits",
      () => `expected ${JSON.stringify(expectedLimits)}, got ${JSON.stringify(limits)}`,
    );
    for (const limit of limits) this.storeLimit(server, limit);
    const unclaimed = !server.hosted && server.owner === null;
    check((reply.claim_url !== undefined) === unclaimed, "claim-url-only-while-unclaimed", () => JSON.stringify(reply));
    if (unclaimed) {
      const url = new URL(String(reply.claim_url));
      const code = url.searchParams.get("code") ?? "";
      check(url.origin === PUBLIC_URL && url.pathname === "/services/claim" && /^[A-Z0-9]{4}-[A-Z0-9]{4}-[A-Z0-9]{4}$/.test(code), "claim-url-shape", () => url.href);
      if (server.claim && server.claim.expiresAt > this.now) {
        check(code === server.claim.code, "claim-code-kept-while-valid", () => `${server.claim?.code} became ${code}`);
      } else {
        if (server.claim) this.labels.add("claim-code-reissued");
        server.claim = { code, expiresAt: this.now + CLAIM_TTL };
      }
    }
    await this.publish(server);
  }

  private async disconnect(server: ServerModel) {
    await this.services.server.disconnected(server.keyId);
    await this.settle();
    server.connected = false;
    server.lastSeen = this.now;
  }

  private async ping(server: ServerModel) {
    await this.services.server.seen(server.keyId);
    await this.settle();
    server.lastSeen = this.now;
  }

  private async publish(server: ServerModel) {
    if (!server.connected) return;
    const tenants = server.tenants.flatMap((tenant) => (tenant ? [{ ...tenant }] : []));
    const kept = new Set(tenants.map((tenant) => tenant.id));
    const purged = [...server.seen].filter((id) => !kept.has(id) && (server.published ?? []).some((tenant) => tenant.id === id));
    const billing = this.billingRows().filter((row) => row.server_key === server.keyId);
    const livePurged = purged.filter((id) => this.liveInStripe(this.billingRow(server, id)?.stripe_customer_id).length > 0);
    const handled = await this.send(server, "tenants", {
      tenants: tenants.map((tenant) => ({ id: tenant.id, name: tenant.name, deleted: tenant.deleted, access: this.accessBody(tenant.mask) })),
    });
    server.published = tenants;
    server.lastSeen = this.now;
    if (!server.confirmed) this.probe(server);
    for (const tenant of tenants) server.seen.add(tenant.id);
    const after = this.billingRows().filter((row) => row.server_key === server.keyId);
    for (const row of billing) {
      if (!kept.has(row.tenant_id)) continue;
      const now = after.find((candidate) => candidate.tenant_id === row.tenant_id);
      check(JSON.stringify(now) === JSON.stringify(row), "snapshots-keep-billing", () => `${JSON.stringify(row)} became ${JSON.stringify(now)}`);
    }
    if (!this.stripe.outage) {
      for (const id of purged) {
        const live = this.liveInStripe(this.billingRow(server, id)?.stripe_customer_id);
        check(live.length === 0, "purge-ends-billing", () => `${id}: ${live.map((subscription) => subscription.id).join(", ")}`);
      }
      if (livePurged.length > 0) this.labels.add("purge-cancelled");
    }
    this.deliver(server, handled);
    this.labels.add(server.hosted ? "published-hosted" : "published-self-hosted");
  }

  private async claim(user: UserName, server: ServerModel) {
    const code = server.claim?.code ?? UNKNOWN_CODE;
    const target = this.servers.find((candidate) => candidate.claim?.code === code && candidate.owner === null && candidate.claim.expiresAt > this.now);
    const reply = await this.call("/services/api/claim", { method: "POST", user, body: { code: code.toLowerCase() } });
    if (!target) {
      check(reply.status === 403 && objectOf(reply.body).code === "claim_invalid", "claim-needs-a-live-code", () => JSON.stringify(reply));
      this.labels.add("claim-refused");
      return;
    }
    check(reply.status === 200 && objectOf(reply.body).server_key === target.keyId, "claim-succeeds", () => JSON.stringify(reply));
    target.owner = user;
    target.claim = null;
    this.labels.add("claimed");
  }

  private async grant(user: UserName, origin: string) {
    const known = this.servers.filter((server) => server.introduced && server.origin === origin);
    const writable = (server: ServerModel) =>
      (server.published ?? []).some((tenant) => !tenant.deleted && this.permissions(tenant.mask, user, server.confirmed).includes("tenants:write"));
    const satisfies = (server: ServerModel) => server.hosted || server.owner === user || writable(server);
    const allowed = known.filter(satisfies);
    const reply = await this.call("/services/api/tenant-grants", { method: "POST", user, body: { server: origin, tenant_id: NEW_TENANT } });
    if (allowed.length === 0) {
      check(reply.status === 403 && objectOf(reply.body).code === "not_allowed", "grant-only-to-claimer-or-writer", () => `${user} on ${origin}: ${JSON.stringify(reply)}`);
      this.labels.add("grant-refused");
      return;
    }
    const grant = objectOf(reply.body).grant;
    check(reply.status === 200 && typeof grant === "string", "grant-issued", () => `${user} on ${origin}: ${JSON.stringify(reply)}`);
    const claims = decodeJwt(String(grant));
    const bound = allowed.find((server) => server.keyId === claims.server_key);
    check(bound !== undefined, "grant-bound-to-a-satisfying-key", () => `${user} on ${origin}: bound to ${String(claims.server_key)}, allowed ${allowed.map((server) => server.keyId).join(", ")}`);
    check(!allowed.some((server) => server.confirmed) || bound?.confirmed === true, "grant-prefers-a-confirmed-key", () => `${user} on ${origin}: bound to ${String(claims.server_key)}`);
    if (known.length > 1) this.labels.add("grant-shared-origin");
    if (bound && this.realServer(origin) !== bound) this.labels.add("grant-bound-to-squatter");
    this.labels.add(bound?.hosted ? "grant-hosted" : bound?.owner === user ? "grant-claimer" : "grant-writer");
  }

  private shownConnected(server: ServerModel) {
    return server.connected && this.now - server.lastSeen <= CONNECTED_WITHIN;
  }

  private expectedTenants(user: UserName) {
    return this.servers
      .flatMap((server) =>
        (server.published ?? []).flatMap((tenant) => {
          const permissions = this.permissions(tenant.mask, user, server.confirmed);
          if (!server.confirmed && this.permissions(tenant.mask, user).length > permissions.length) this.labels.add("domain-hidden-while-unconfirmed");
          return permissions.length === 0
            ? []
            : [
                {
                  server_key: server.keyId,
                  tenant_id: tenant.id,
                  name: tenant.name,
                  deleted: tenant.deleted,
                  origin: server.origin,
                  origin_confirmed: server.confirmed,
                  connected: this.shownConnected(server),
                  hosted: server.hosted,
                  permissions,
                },
              ];
        }),
      )
      .sort((a, b) => a.name.localeCompare(b.name) || a.server_key.localeCompare(b.server_key) || a.tenant_id.localeCompare(b.tenant_id));
  }

  private async list(user: UserName) {
    const reply = await this.call("/services/api/me/tenants", { user });
    check(reply.status === 200 && Array.isArray(reply.body), "list-tenants", () => JSON.stringify(reply));
    const listed = (reply.body as JsonObject[]).map((tenant) => ({
      server_key: tenant.server_key,
      tenant_id: tenant.tenant_id,
      name: tenant.name,
      deleted: tenant.deleted,
      origin: tenant.origin,
      origin_confirmed: tenant.origin_confirmed,
      connected: tenant.connected,
      hosted: tenant.hosted,
      permissions: tenant.permissions,
    }));
    const expected = this.expectedTenants(user);
    check(JSON.stringify(listed) === JSON.stringify(expected), "sees-exactly-matching-tenants", () => `${user}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(listed)}`);
    if (expected.length > 0) this.labels.add("listed-tenants");
    if (this.servers.some((server) => server.connected && !this.shownConnected(server) && expected.some((tenant) => tenant.server_key === server.keyId))) this.labels.add("shown-offline-while-silent");
  }

  private async detail(user: UserName, server: ServerModel, tenant: string) {
    const reply = await this.call(`/services/api/tenants/${server.keyId}/${tenant}`, { user });
    const expected = this.expectedTenants(user).find((candidate) => candidate.server_key === server.keyId && candidate.tenant_id === tenant);
    if (!expected) {
      check(reply.status === 404, "detail-only-for-matching-tenants", () => `${user}: ${JSON.stringify(reply)}`);
      return;
    }
    const body = objectOf(reply.body);
    check(reply.status === 200, "detail", () => JSON.stringify(reply));
    check(JSON.stringify(body.permissions) === JSON.stringify(expected.permissions), "detail-permissions", () => JSON.stringify(body));
    check(body.connected === expected.connected && body.origin_confirmed === expected.origin_confirmed, "detail-connection", () => JSON.stringify(body));
    check(body.enrollment_limit === this.expectedLimit(server, tenant), "detail-limit", () => `expected ${this.expectedLimit(server, tenant)}, got ${JSON.stringify(body)}`);
  }

  private billingDecision(user: UserName, server: ServerModel, tenant: string): "allowed" | "refused" | "unreachable" {
    if (!server.hosted || !everPublished(server, tenant)) return "refused";
    if (server.connected) {
      if (server.authorize === "timeout") return "unreachable";
      const current = server.tenants.find((candidate) => candidate?.id === tenant);
      return current && !current.deleted && this.permissions(current.mask, user).includes("billing:manage") ? "allowed" : "refused";
    }
    const published = server.published?.find((candidate) => candidate.id === tenant);
    return published && this.permissions(published.mask, user, server.confirmed).includes("billing:manage") ? "allowed" : "refused";
  }

  private async billing(user: UserName, server: ServerModel, tenant: string) {
    const reference = referenceFor(server, tenant);
    const decision = this.billingDecision(user, server, tenant);
    const customer = this.billingRow(server, tenant)?.stripe_customer_id ?? null;
    const expectedKind = this.liveInStripe(customer).length > 0 ? "portal" : "checkout";
    const storedKind = this.liveInD1(server, tenant) ? "portal" : "checkout";
    const answers = this.answered.length;
    const stripeRequests = this.stripe.requests.length;
    const before = { customers: this.stripe.customers.size, checkouts: this.stripe.checkouts.size, portals: this.stripe.portals.length };
    const response = await this.services.handle(
      new Request(`${PUBLIC_URL}/services/api/tenants/${server.keyId}/${tenant}/billing`, {
        method: "POST",
        headers: { origin: PUBLIC_URL, cookie: this.cookieHeader(user) },
      }),
    );
    const reply = await this.reply(response, decision === "unreachable");
    if (this.stripe.outage) return;
    const asked = this.answered.slice(answers);
    if (server.hosted && server.connected && server.authorize === "answer" && everPublished(server, tenant)) {
      const asks = decision === "allowed" && storedKind !== expectedKind ? 2 : 1;
      check(
        asked.length === asks && asked.every((entry) => entry.user === this.users[user] && entry.reference === reference),
        "billing-asks-the-connected-server",
        () => `${user} on ${reference}: asked ${JSON.stringify(asked)}, expected ${asks}`,
      );
      if (asks === 2) this.labels.add("billing-reauthorized");
    }
    if (!server.connected) check(asked.length === 0, "billing-falls-back-only-while-disconnected", () => JSON.stringify(asked));
    const created = {
      customers: [...this.stripe.customers.values()].slice(before.customers),
      checkouts: [...this.stripe.checkouts.values()].slice(before.checkouts),
      portals: this.stripe.portals.slice(before.portals),
    };
    if (decision !== "allowed") {
      check(
        reply.status >= 400 && created.customers.length + created.checkouts.length + created.portals.length === 0,
        "billing-only-when-allowed",
        () => `${user} on ${reference} (${decision}): ${reply.status} ${JSON.stringify(reply.body)}`,
      );
      if (decision === "unreachable") check(reply.status === 503, "billing-refused-when-unreachable", () => JSON.stringify(reply));
      check(this.stripe.requests.length === stripeRequests, "no-stripe-before-authorization", () => this.stripe.requests.slice(stripeRequests).join(", "));
      this.labels.add(decision === "unreachable" ? "billing-unreachable" : server.connected ? "billing-live-denied" : "billing-fallback-refused");
      return;
    }
    this.labels.add(server.connected ? "billing-live-allowed" : "billing-fallback-allowed");
    const body = objectOf(reply.body);
    check(reply.status === 200 && body.kind === expectedKind, "checkout-without-subscription-portal-with", () => `expected ${expectedKind}: ${JSON.stringify(reply)}`);
    const tenantCustomer = this.billingRow(server, tenant)?.stripe_customer_id ?? "";
    const record = this.stripe.customers.get(tenantCustomer);
    check(record?.metadata.server_key === server.keyId && record.metadata.tenant_id === tenant, "tenant-is-the-customer", () => JSON.stringify(record));
    check(customer === null || customer === tenantCustomer, "tenant-keeps-its-customer", () => `${customer} became ${tenantCustomer}`);
    if (expectedKind === "portal") {
      check(created.portals.length === 1 && created.portals[0] === tenantCustomer && body.url === `https://billing.stripe.test/p/${tenantCustomer}`, "portal-for-the-tenant", () => JSON.stringify(created));
      this.labels.add("billing-portal");
      return;
    }
    const session = created.checkouts[0];
    check(created.checkouts.length === 1 && session?.customer === tenantCustomer && session.url === body.url, "checkout-for-the-tenant", () => JSON.stringify(created.checkouts));
    check(session?.subscriptionMetadata.server_key === server.keyId && session.subscriptionMetadata.tenant_id === tenant, "checkout-names-the-tenant", () => JSON.stringify(session?.subscriptionMetadata));
    this.checkouts.push({ session: session?.id ?? "", state: "open" });
    this.labels.add("billing-checkout");
  }

  private async checkout(index: number, pay: boolean) {
    const checkout = this.checkouts[index] ?? fail("checkout", `no checkout ${index}`);
    if (pay) {
      check(this.stripe.completeCheckout(checkout.session) !== null, "checkout-completes", () => checkout.session);
      checkout.state = "paid";
      this.labels.add("checkout-paid");
    } else {
      this.stripe.abandonCheckout(checkout.session);
      checkout.state = "abandoned";
    }
  }

  private async webhook(id: string, mode: "deliver" | "duplicate" | "drop") {
    const index = this.stripe.events.findIndex((event) => event.id === id);
    const event = this.stripe.events[index] ?? fail("webhook", `no event ${id}`);
    if (mode !== "duplicate") this.stripe.events.splice(index, 1);
    if (mode === "drop") {
      this.labels.add("webhook-dropped");
      return;
    }
    if (this.stripe.events.some((other) => other.subscription === event.subscription && other.sequence < event.sequence)) this.labels.add("webhook-out-of-order");
    if (mode === "duplicate") this.labels.add("webhook-duplicated");
    const before = new Map(this.servers.map((server) => [server.keyId, new Map([...server.limits].map(([tenant, entry]) => [tenant, entry.limit]))]));
    const signature = await this.webhookSigner.webhooks.generateTestHeaderStringAsync({ payload: event.payload, secret: WEBHOOK_SECRET });
    const response = await this.services.handle(
      new Request(`${PUBLIC_URL}/services/api/stripe/webhook`, {
        method: "POST",
        headers: { "content-type": "application/json", "stripe-signature": signature },
        body: event.payload,
      }),
    );
    const reply = await this.reply(response);
    if (this.stripe.outage && reply.status === 503) {
      if (mode === "deliver") this.stripe.events.splice(index, 0, event);
      this.labels.add("webhook-retried");
      return;
    }
    check(reply.status === 200, "webhook-accepted", () => `${event.type}: ${JSON.stringify(reply)}`);
    for (const server of this.servers) {
      for (const [tenant, { limit }] of server.limits) {
        const previous = before.get(server.keyId)?.get(tenant);
        if (previous === FREE_DEVICES && limit === null) this.labels.add("limit-lifted");
        if (previous === null && limit === FREE_DEVICES) this.labels.add("limit-restored");
      }
    }
  }

  private async cron() {
    const healthy = !this.stripe.outage;
    const meterStart = this.stripe.meterEvents.length;
    await this.services.dailyCron();
    await this.settle();
    this.labels.add("cron");
    if (!healthy) return;
    for (const row of this.billingRows()) {
      if (!row.stripe_customer_id) continue;
      const live = this.liveInStripe(row.stripe_customer_id);
      check(live.length <= 1, "one-live-subscription-per-tenant", () => `${row.tenant_id}: ${live.map((subscription) => subscription.id).join(", ")}`);
      const current = row.stripe_subscription_id ? this.stripe.subscriptions.get(row.stripe_subscription_id) : undefined;
      const expected = live[0] ?? current;
      check(row.stripe_subscription_id === (expected?.id ?? null) && row.subscription_status === (expected?.status ?? null), "cron-resyncs-subscriptions", () => `D1 ${JSON.stringify(row)}, Stripe ${expected?.id} ${expected?.status}`);
    }
    const expected = new Map<string, number>();
    for (const server of this.servers) {
      if (!server.hosted || !server.connected) continue;
      for (const tenant of server.tenants) {
        if (!tenant || tenant.deleted) continue;
        const row = this.billingRow(server, tenant.id);
        if (!row?.stripe_customer_id || !this.liveInD1(server, tenant.id)) continue;
        expected.set(row.stripe_customer_id, Math.max(0, (server.devices.get(tenant.id) ?? 0) - FREE_DEVICES));
      }
    }
    const reported = new Map(this.stripe.meterEvents.slice(meterStart).map((event) => [event.identifier, event]));
    check(reported.size === expected.size, "metering-only-subscribed-hosted-tenants", () => `expected ${JSON.stringify([...expected])}, got ${JSON.stringify([...reported])}`);
    for (const [customer, value] of expected) {
      const event = reported.get(`${customer}:${date(this.now)}`);
      check(event?.value === value && event.customer === customer, "metering", () => `expected ${value} for ${customer}, got ${JSON.stringify(event)}`);
      if (value > 0) this.labels.add("metered");
    }
  }

  private billingRows(): BillingRow[] {
    return this.db
      .prepare("SELECT server_key, tenant_id, stripe_customer_id, stripe_subscription_id, subscription_status FROM tenants ORDER BY server_key, tenant_id")
      .all()
      .map((row) => ({
        server_key: String(row.server_key),
        tenant_id: String(row.tenant_id),
        stripe_customer_id: row.stripe_customer_id === null ? null : String(row.stripe_customer_id),
        stripe_subscription_id: row.stripe_subscription_id === null ? null : String(row.stripe_subscription_id),
        subscription_status: row.subscription_status === null ? null : String(row.subscription_status),
      }));
  }

  private billingRow(server: ServerModel, tenant: string) {
    return this.billingRows().find((row) => row.server_key === server.keyId && row.tenant_id === tenant);
  }

  private limitVersion(server: ServerModel, tenant: string) {
    const row = this.db.prepare("SELECT limit_version FROM tenants WHERE server_key = ?1 AND tenant_id = ?2").get(server.keyId, tenant) as { limit_version: number } | undefined;
    return row?.limit_version ?? 0;
  }

  private liveInD1(server: ServerModel, tenant: string) {
    const status = this.billingRow(server, tenant)?.subscription_status;
    return status !== null && status !== undefined && isLiveStatus(status);
  }

  private liveInStripe(customer: string | null | undefined) {
    return customer ? this.stripe.liveSubscriptionsOf(customer) : [];
  }

  checkInvariants() {
    check(this.stripe.unknownRequests.length === 0, "stripe-requests-known", () => this.stripe.unknownRequests.join(", "));
    check(this.violations.length === 0, "servers-see-only-valid-requests", () => this.violations.join("; "));
    const holders = new Map(this.billingRows().flatMap((row) => (row.stripe_customer_id ? [[row.stripe_customer_id, row] as const] : [])));
    for (const customer of this.stripe.customers.values()) {
      const row = holders.get(customer.id);
      check(row !== undefined && customer.metadata.server_key === row.server_key && customer.metadata.tenant_id === row.tenant_id, "every-customer-is-a-tenant", () => `${customer.id} ${JSON.stringify(customer.metadata)}`);
    }
    for (const server of this.servers) {
      const row = this.db.prepare("SELECT origin, connected, owner_user_id, origin_confirmed FROM servers WHERE key_id = ?1").get(server.keyId) as
        | { origin: string | null; connected: number; owner_user_id: string | null; origin_confirmed: number }
        | undefined;
      if (!server.introduced) {
        check(row === undefined, "servers-appear-on-connect", () => JSON.stringify(row));
        continue;
      }
      check(row?.connected === (server.connected ? 1 : 0), "connected-follows-the-connection", () => `${server.keyId}: ${JSON.stringify(row)}`);
      check(row?.origin === server.origin, "origin-from-hello", () => JSON.stringify(row));
      check(row?.origin_confirmed === (server.confirmed ? 1 : 0), "origin-confirmed-only-by-its-own-health", () => `${server.keyId}: ${JSON.stringify(row)}`);
      if (server.confirmed) check(this.realServer(server.origin) === server, "squatter-never-confirmed", () => server.keyId);
      check(row?.owner_user_id === (server.owner ? this.users[server.owner] : null), "only-the-claimer-owns", () => `${server.owner}: ${JSON.stringify(row)}`);
      const published = server.published ?? [];
      const tenants = this.db.prepare("SELECT tenant_id, name, deleted FROM tenants WHERE server_key = ?1 ORDER BY tenant_id").all(server.keyId);
      const expectedTenants = [...server.seen]
        .map((id) => {
          const last = published.find((tenant) => tenant.id === id);
          const slot = TENANT_SLOTS.findIndex((_, index) => tenantId(server.index, index) === id);
          return { tenant_id: id, name: `${SERVERS[server.index]?.name} ${TENANT_SLOTS[slot]}`, deleted: !last || last.deleted ? 1 : 0 };
        })
        .sort((a, b) => a.tenant_id.localeCompare(b.tenant_id));
      check(JSON.stringify(tenants) === JSON.stringify(expectedTenants), "tenants-follow-snapshots", () => `${JSON.stringify(tenants)} vs ${JSON.stringify(expectedTenants)}`);
      const access = this.db
        .prepare("SELECT tenant_id, kind, value, permissions FROM tenant_access WHERE server_key = ?1")
        .all(server.keyId)
        .map((entry) => `${String(entry.tenant_id)} ${String(entry.kind)} ${String(entry.value)} ${String(entry.permissions)}`)
        .sort();
      const expectedAccess = published
        .flatMap((tenant) =>
          this.entries(tenant.mask).map(
            (entry) => `${tenant.id} ${entry.kind} ${entry.kind === "subject" ? entry.value : entry.value.toLowerCase()} ${JSON.stringify(sorted(entry.permissions))}`,
          ),
        )
        .sort();
      check(JSON.stringify(access) === JSON.stringify(expectedAccess), "access-equals-last-snapshot", () => `${JSON.stringify(access)} vs ${JSON.stringify(expectedAccess)}`);
      if (server.hosted && server.connected) {
        for (const tenant of published) {
          if (tenant.deleted) continue;
          const expected = this.expectedLimit(server, tenant.id);
          const stored = server.limits.get(tenant.id);
          check(stored?.limit === expected, "hosted-limit-follows-subscription", () => `${tenant.id}: server has ${JSON.stringify(stored)}, expected ${expected}`);
        }
      }
      if (!server.hosted) check(server.limits.size === 0, "self-hosted-never-limited", () => JSON.stringify([...server.limits]));
    }
  }

  snapshot() {
    return {
      now: this.now,
      servers: this.servers.map((server) => ({
        connected: server.connected,
        owner: server.owner,
        published: server.published?.length ?? null,
        limits: [...server.limits.values()].map((entry) => entry.limit),
      })),
      billing: this.billingRows().map((row) => row.subscription_status),
      stripe: [...this.stripe.subscriptions.values()].map((subscription) => subscription.status),
      queuedWebhooks: this.stripe.events.length,
    };
  }
}