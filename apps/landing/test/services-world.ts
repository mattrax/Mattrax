import { Effect, Layer } from "effect";
import type { Clock } from "effect";
import Stripe from "stripe";
import { createServicesApp } from "../src/services/app";
import type { ServicesApp } from "../src/services/app";
import { DAY, HOUR } from "../src/services/common";
import { Connections } from "../src/services/connections";
import type { RequestOutcome } from "../src/services/connections";
import { BurstLimit, Entropy, KeyAudit, Mailer, ServicesConfig, Vendor, VendorTrust } from "../src/services/platform";
import { limitFor } from "../src/services/billing";
import type { CloudRequest, Limits } from "../src/services/protocol";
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
const CONNECTED_WITHIN = 120;
const SIGNED_IN_MAX_AGE = 600;
const ROUTE_MAX_AGE = 90 * DAY;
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
export const TENANT_SLOTS = ["A0", "B1"] as const;
const tenantId = (server: number, slot: number) => `tnt_01JH6Z3Q8YV7M2K4D9R5T0W${"CDEF"[server]}${TENANT_SLOTS[slot]}`;
const NEW_TENANT = "tnt_01JH6Z3Q8YV7M2K4D9R5T0WZZ0";

type Kind = "subject" | "email" | "email_domain";
export const SIGN_INS = ["fresh", "stale", "elsewhere", "forged"] as const;
export type SignInToken = (typeof SIGN_INS)[number];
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
  | { readonly kind: "purge"; readonly server: number; readonly slot: number }
  | { readonly kind: "setAccess"; readonly server: number; readonly slot: number; readonly mask: number }
  | { readonly kind: "setDevices"; readonly server: number; readonly slot: number; readonly devices: number }
  | { readonly kind: "accessMode"; readonly server: number; readonly mode: "answer" | "timeout" }
  | { readonly kind: "ping"; readonly server: number }
  | { readonly kind: "rehost"; readonly server: number }
  | { readonly kind: "signIn"; readonly user: UserName; readonly server: number; readonly token: SignInToken }
  | { readonly kind: "grant"; readonly user: UserName; readonly server: number }
  | { readonly kind: "list"; readonly user: UserName }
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

interface ServerModel {
  readonly index: number;
  readonly keyId: string;
  readonly origin: string;
  hosted: boolean;
  connected: boolean;
  introduced: boolean;
  readonly tenants: (TenantModel | null)[];
  readonly states: TenantState[];
  limits: Limits | null;
  limitsHosted: boolean | null;
  readonly devices: Map<string, number>;
  access: "answer" | "timeout";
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
const limitsOf = (value: JsonValue | undefined): Limits => {
  const object = value !== null && typeof value === "object" && !Array.isArray(value) ? value : {};
  return {
    version: typeof object.version === "number" ? object.version : -1,
    limit: typeof object.limit === "number" ? object.limit : null,
    exempt: Array.isArray(object.exempt) ? object.exempt.map(String) : [],
  };
};
const date = (seconds: number) => new Date(seconds * 1000).toISOString().slice(0, 10);
const sorted = (values: Iterable<string>) => [...values].sort();

const decodeJwtPart = (token: string, index: number): JsonObject => {
  const part = token.split(".")[index] ?? "";
  return objectOf(parseJson(Buffer.from(part, "base64url").toString("utf8")));
};

const decodeJwt = (token: string) => decodeJwtPart(token, 1);
const routeOf = (user: UserName, keyId: string) => `${user} ${keyId}`;
const base64url = (bytes: Uint8Array) => Buffer.from(bytes).toString("base64url");

const asciiLower = (value: string) => value.replaceAll(/[A-Z]/g, (letter) => letter.toLowerCase());

export class ServicesWorld {
  now = START;
  readonly labels = new Set<string>();
  readonly mail: SentMail[] = [];
  readonly checkouts: CheckoutModel[] = [];
  readonly routes = new Map<string, number>();
  readonly hostedKeys: string[] = SERVERS.flatMap((server) => (server.hosted ? [server.keyId] : []));
  readonly servers: ServerModel[] = SERVERS.map((server, index) => ({
    index,
    keyId: server.keyId,
    origin: server.origin,
    hosted: server.hosted,
    connected: false,
    introduced: false,
    tenants: TENANT_SLOTS.map(() => null),
    states: TENANT_SLOTS.map(() => "absent"),
    limits: null,
    limitsHosted: null,
    devices: new Map(),
    access: "answer",
    lastSeen: START,
  }));
  readonly users = {} as Record<UserName, string>;
  readonly names = {} as Record<UserName, string>;
  private readonly violations: string[] = [];
  private readonly asked: { readonly user: UserName; readonly keyId: string }[] = [];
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
          hostedServerKeys: self.hostedKeys,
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

  private permissions(mask: number, user: UserName): string[] {
    const account = this.account(user);
    const domain = account.email.split("@")[1] ?? "";
    const granted = new Set<string>();
    ACCESS.forEach((entry, index) => {
      if ((mask & (1 << index)) === 0) return;
      const value = entry.value(this.users);
      const matches =
        (entry.kind === "subject" && value === account.id) ||
        (entry.kind === "email" && asciiLower(value) === account.email) ||
        (entry.kind === "email_domain" && asciiLower(value) === domain);
      if (matches) entry.permissions.forEach((permission) => granted.add(permission));
    });
    return sorted(granted);
  }

  private present(server: ServerModel) {
    return server.tenants.flatMap((tenant) => (tenant && !tenant.deleted ? [tenant] : []));
  }

  private answer(server: ServerModel, user: UserName) {
    return this.present(server).flatMap((tenant) => {
      const permissions = this.permissions(tenant.mask, user);
      return permissions.length === 0 ? [] : [{ tenant_id: tenant.id, name: tenant.name, permissions }];
    });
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
    const row = this.db.prepare("SELECT id, name, emailVerified FROM user WHERE email = ?1").get(email.toLowerCase()) as { id: string; name: string; emailVerified: number } | undefined;
    check(row?.emailVerified === 1, "sign-in", () => `${user}'s email is not verified after an email code`);
    this.users[user] = row?.id ?? "";
    this.names[user] = row?.name ?? "";
  }

  receive(keyId: string, request: CloudRequest): RequestOutcome {
    const server = this.servers.find((candidate) => candidate.keyId === keyId);
    if (!server?.connected) return { error: { code: "not_connected", message: "The server is not connected." } };
    switch (request.type) {
      case "limits": {
        if (!server.hosted && request.body.limit !== null) this.violations.push(`self-hosted ${keyId} received limits ${JSON.stringify(request.body)}`);
        this.storeLimits(server, request.body);
        return { ok: {} };
      }
      case "usage":
        return { ok: { tenants: this.present(server).map((tenant) => ({ tenant_id: tenant.id, active_devices: server.devices.get(tenant.id) ?? 0 })) } };
      case "access": {
        if (server.access === "timeout") return { error: { code: "timeout", message: "The server did not answer in time." } };
        const account = request.body.account;
        const user = USERS.find((name) => this.users[name] === account.sub);
        if (!user || account.email !== EMAILS[user].toLowerCase() || account.email_verified !== true || account.name !== this.names[user]) {
          this.violations.push(`access named an account Cloud never issued: ${JSON.stringify(account)}`);
          return { ok: { tenants: [] } };
        }
        this.asked.push({ user, keyId });
        return { ok: { tenants: this.answer(server, user) } };
      }
    }
  }

  private storeLimits(server: ServerModel, limits: Limits) {
    const stored = server.limits;
    if (stored && stored.version >= limits.version) {
      if (stored.version === limits.version && JSON.stringify(stored) !== JSON.stringify(limits)) this.violations.push(`limits version ${limits.version} of ${server.keyId} carried two values`);
      if (stored.version > limits.version) this.labels.add("stale-limit-ignored");
      return;
    }
    server.limits = { version: limits.version, limit: limits.limit, exempt: [...limits.exempt] };
    server.limitsHosted = server.hosted;
  }

  private limitOf(server: ServerModel, tenant: string) {
    return server.limits ? limitFor(server.limits, tenant) : null;
  }


  private async send(server: ServerModel, type: string, body: unknown) {
    const handled = await this.services.server.handle(server.keyId, type, body, { reserveApns: async () => true, ip: IP });
    await this.settle();
    return handled.reply;
  }

  choices(): WeightedAction[] {
    const out: WeightedAction[] = [];
    const add = (action: Action, weight = 1) => out.push({ action, weight });
    this.servers.forEach((server, index) => {
      if (server.connected) {
        add({ kind: "disconnect", server: index }, index === 1 ? 2 : 1);
        add({ kind: "accessMode", server: index, mode: server.access === "answer" ? "timeout" : "answer" });
        add({ kind: "ping", server: index }, 2);
        if (SERVERS[index]?.name === "Fabrikam") add({ kind: "rehost", server: index });
        for (const user of USERS) for (const token of SIGN_INS) add({ kind: "signIn", user, server: index, token }, token === "fresh" ? 4 : 1);
      } else {
        add({ kind: "connect", server: index }, index === 1 ? 1 : server.hosted ? 10 : 4);
      }
      TENANT_SLOTS.forEach((_, slot) => {
        const state = server.states[slot];
        for (const next of ["absent", "live", "deleted"] as const) if (next !== state) add({ kind: "setTenant", server: index, slot, state: next }, next === "live" ? (server.hosted ? 6 : 3) : 1);
        if (state !== "absent") {
          if (server.connected) add({ kind: "purge", server: index, slot }, server.hosted ? 2 : 1);
          const mask = server.tenants[slot]?.mask ?? 0;
          ACCESS.forEach((entry, bit) => add({ kind: "setAccess", server: index, slot, mask: mask ^ (1 << bit) }, server.hosted && entry.permissions.includes("billing:manage") ? 3 : 1));
          if (server.hosted) {
            DEVICE_COUNTS.forEach((devices) => add({ kind: "setDevices", server: index, slot, devices }));
            for (const user of USERS) add({ kind: "billing", user, server: index, slot }, 5);
          }
        }
      });
      if (!server.hosted && server.states.some((state) => state !== "absent")) for (const user of USERS) add({ kind: "billing", user, server: index, slot: 0 });
    });
    for (const user of USERS) {
      add({ kind: "list", user }, 3);
      this.servers.forEach((_, server) => add({ kind: "grant", user, server }));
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
        this.server(action.server).connected = false;
        return;
      case "setTenant":
        return this.setTenant(this.server(action.server), action.slot, action.state);
      case "purge":
        return this.purge(this.server(action.server), action.slot);
      case "setAccess": {
        const tenant = this.server(action.server).tenants[action.slot];
        if (tenant) tenant.mask = action.mask & (ACCESS_MASKS - 1);
        return;
      }
      case "setDevices": {
        const server = this.server(action.server);
        server.devices.set(tenantId(server.index, action.slot), action.devices);
        return;
      }
      case "accessMode":
        this.server(action.server).access = action.mode;
        return;
      case "ping":
        return this.ping(this.server(action.server));
      case "rehost":
        return this.rehost(this.server(action.server));
      case "signIn":
        return this.signInTo(action.user, this.server(action.server), action.token);
      case "grant":
        return this.grant(action.user, this.server(action.server));
      case "list":
        return this.list(action.user);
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
        return this.advance(action.seconds);
      case "cron":
        return this.cron();
    }
  }

  private advance(seconds: number) {
    this.now += seconds;
    this.stripe.tick();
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

  private expectedLimits(server: ServerModel) {
    const subscribed = this.billingRows()
      .filter((row) => row.server_key === server.keyId && row.subscription_status !== null && isLiveStatus(row.subscription_status))
      .map((row) => row.tenant_id);
    return { version: this.limitsVersion(server), limit: server.hosted ? FREE_DEVICES : null, exempt: server.hosted ? sorted(subscribed) : [] };
  }

  private rehost(server: ServerModel) {
    server.hosted = !server.hosted;
    const at = this.hostedKeys.indexOf(server.keyId);
    if (server.hosted && at < 0) this.hostedKeys.push(server.keyId);
    if (!server.hosted && at >= 0) this.hostedKeys.splice(at, 1);
    server.connected = false;
    this.labels.add("hosted-changed");
  }

  private async connect(server: ServerModel) {
    const allowed = await this.services.server.connected(server.keyId, `public-${server.index}`, IP);
    await this.settle();
    check(allowed, "connect-accepted", () => server.keyId);
    server.connected = true;
    server.lastSeen = this.now;
    if (server.introduced) this.labels.add("reconnected");
    server.introduced = true;
    const reply = await this.send(server, "hello", { origin: server.origin, version: "1.0.0" });
    check("ok" in reply, "hello-accepted", () => JSON.stringify(reply));
    const body = "ok" in reply ? (reply.ok as JsonObject) : {};
    check(JSON.stringify(Object.keys(body)) === JSON.stringify(["limits"]), "hello-reply-is-only-limits", () => JSON.stringify(body));
    const limits = limitsOf(body.limits);
    const expectedLimits = this.expectedLimits(server);
    check(
      limits.version === expectedLimits.version && limits.limit === expectedLimits.limit && JSON.stringify(sorted(limits.exempt)) === JSON.stringify(expectedLimits.exempt),
      "hello-limits",
      () => `expected ${JSON.stringify(expectedLimits)}, got ${JSON.stringify(limits)}`,
    );
    const rehosted = server.limits !== null && server.limitsHosted !== server.hosted;
    if (rehosted) {
      check(limits.version > (server.limits?.version ?? -1), "limits-follow-hosted", () => `${server.keyId} is now ${server.hosted ? "hosted" : "self-hosted"} but hello sent ${JSON.stringify(limits)} over stored ${JSON.stringify(server.limits)}`);
      this.labels.add("limits-follow-hosted");
    }
    this.storeLimits(server, limits);
  }

  private async ping(server: ServerModel) {
    await this.services.server.seen(server.keyId);
    await this.settle();
    server.lastSeen = this.now;
  }

  private async purge(server: ServerModel, slot: number) {
    const tenant = server.tenants[slot];
    if (!tenant) return;
    this.setTenant(server, slot, "absent");
    const customer = this.billingRow(server, tenant.id)?.stripe_customer_id;
    const hadLive = this.liveInStripe(customer).length > 0;
    const outage = this.stripe.outage;
    const reply = await this.send(server, "purged", { tenant_id: tenant.id });
    server.lastSeen = this.now;
    if (outage && customer !== undefined) {
      check("ok" in reply || reply.error.code === "services_unavailable", "purged-fails-only-on-stripe", () => JSON.stringify(reply));
      return;
    }
    check("ok" in reply, "purged-accepted", () => JSON.stringify(reply));
    const live = this.liveInStripe(customer);
    check(live.length === 0, "purge-ends-billing", () => `${tenant.id}: ${live.map((subscription) => subscription.id).join(", ")}`);
    if (hadLive) this.labels.add("purge-cancelled");
  }

  private async idToken(user: UserName, audience: string) {
    const reply = await this.call("/services/api/id-token", { method: "POST", user, body: { audience } });
    const token = objectOf(reply.body).id_token;
    check(reply.status === 200 && typeof token === "string", "id-token-issued", () => JSON.stringify(reply));
    return String(token);
  }

  private async forge(token: string) {
    const [header, payload] = token.split(".");
    const pair = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, false, ["sign", "verify"]);
    const signature = new Uint8Array(await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, pair.privateKey, new TextEncoder().encode(`${header}.${payload}`)));
    return `${header}.${payload}.${base64url(signature)}`;
  }

  private async signInTo(user: UserName, server: ServerModel, kind: SignInToken) {
    const elsewhere = ORIGINS.find((origin) => origin !== server.origin) ?? CLOUD;
    let token = await this.idToken(user, kind === "elsewhere" ? elsewhere : server.origin);
    if (kind === "forged") token = await this.forge(token);
    if (kind === "stale") this.advance(SIGNED_IN_MAX_AGE + 1);
    const reply = await this.send(server, "signed_in", { id_token: token });
    server.lastSeen = this.now;
    if (kind !== "fresh") {
      check("error" in reply && reply.error.code === "invalid_token", "signed-in-needs-a-fresh-cloud-token-for-the-origin", () => `${kind}: ${JSON.stringify(reply)}`);
      this.labels.add(`sign-in-refused-${kind}`);
      return;
    }
    check("ok" in reply, "signed-in-accepted", () => JSON.stringify(reply));
    this.routes.set(routeOf(user, server.keyId), this.now);
    this.labels.add(SERVERS.some((other) => other.keyId !== server.keyId && other.origin === server.origin) ? "signed-in-shared-origin" : "signed-in");
  }

  private async grant(user: UserName, target: ServerModel) {
    const reply = await this.call("/services/api/tenant-grants", { method: "POST", user, body: { server_key: target.keyId, tenant_id: NEW_TENANT } });
    if (!target.introduced) {
      check(reply.status === 404, "grant-needs-a-known-key", () => `${user} on ${target.keyId}: ${JSON.stringify(reply)}`);
      this.labels.add("grant-unknown-key");
      return;
    }
    const grant = objectOf(reply.body).grant;
    check(reply.status === 200 && typeof grant === "string", "grant-issued-to-any-verified-account", () => `${user} on ${target.keyId}: ${JSON.stringify(reply)}`);
    const claims = decodeJwt(String(grant));
    check(claims.server_key === target.keyId && claims.aud === target.origin && claims.sub === this.users[user], "grant-bound-to-the-requested-key", () => JSON.stringify(claims));
    this.labels.add(this.servers.some((server) => server !== target && server.introduced && server.origin === target.origin) ? "grant-shared-origin" : "grant-issued");
  }

  private shownConnected(server: ServerModel) {
    return server.introduced && this.now - server.lastSeen <= CONNECTED_WITHIN;
  }

  private async list(user: UserName) {
    const routed = this.servers.filter((server) => this.routes.has(routeOf(user, server.keyId)));
    const asking = routed.filter((server) => this.shownConnected(server));
    const asks = this.asked.length;
    const expected: JsonObject[] = [];
    const forgotten: ServerModel[] = [];
    for (const server of routed) {
      const offline = { server_key: server.keyId, origin: server.origin, connected: false, hosted: server.hosted, tenants: [] };
      if (!this.shownConnected(server) || !server.connected || server.access === "timeout") {
        expected.push(offline);
        continue;
      }
      const tenants = this.answer(server, user)
        .map((tenant) => ({ ...tenant, subscription: server.hosted ? (this.billingRow(server, tenant.tenant_id)?.subscription_status ?? null) : null }))
        .sort((a, b) => a.name.localeCompare(b.name) || a.tenant_id.localeCompare(b.tenant_id));
      if (tenants.length === 0) {
        forgotten.push(server);
        continue;
      }
      expected.push({ server_key: server.keyId, origin: server.origin, connected: true, hosted: server.hosted, tenants });
    }
    expected.sort((a, b) => (String(a.origin) < String(b.origin) ? -1 : String(a.origin) > String(b.origin) ? 1 : String(a.server_key) < String(b.server_key) ? -1 : 1));
    const reply = await this.call("/services/api/me/tenants", { user });
    check(reply.status === 200 && Array.isArray(reply.body), "list-tenants", () => JSON.stringify(reply));
    check(JSON.stringify(reply.body) === JSON.stringify(expected), "dashboard-equals-live-answers", () => `${user}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(reply.body)}`);
    const answered = this.asked.slice(asks).map((entry) => entry.keyId).sort();
    const shouldAnswer = asking.filter((server) => server.connected && server.access === "answer").map((server) => server.keyId).sort();
    check(JSON.stringify(answered) === JSON.stringify(shouldAnswer), "asks-only-routed-connected-servers", () => `${JSON.stringify(answered)} vs ${JSON.stringify(shouldAnswer)}`);
    for (const server of forgotten) this.routes.delete(routeOf(user, server.keyId));
    if (forgotten.length > 0) this.labels.add("route-forgotten");
    if (expected.some((entry) => entry.connected === true)) this.labels.add("listed-tenants");
    if (expected.some((entry) => entry.connected === false)) this.labels.add("listed-offline");
    if (routed.some((server) => this.shownConnected(server) && (!server.connected || server.access === "timeout"))) this.labels.add("route-kept-on-error");
  }

  private async billing(user: UserName, server: ServerModel, tenant: string) {
    const current = server.tenants.find((candidate) => candidate?.id === tenant && !candidate.deleted);
    const answering = server.connected && server.access === "answer";
    const decision = !server.hosted
      ? "not-billed"
      : !server.introduced
        ? "unknown"
        : !answering
          ? "unreachable"
          : current && this.permissions(current.mask, user).includes("billing:manage")
            ? "allowed"
            : "denied";
    const customer = this.billingRow(server, tenant)?.stripe_customer_id ?? null;
    const expectedKind = this.liveInStripe(customer).length > 0 ? "portal" : "checkout";
    const asks = this.asked.length;
    const stripeRequests = this.stripe.requests.length;
    const before = { customers: this.stripe.customers.size, checkouts: this.stripe.checkouts.size, portals: this.stripe.portals.length };
    const response = await this.services.handle(
      new Request(`${PUBLIC_URL}/services/api/tenants/${server.keyId}/${tenant}/billing`, {
        method: "POST",
        headers: { origin: PUBLIC_URL, cookie: this.cookieHeader(user) },
      }),
    );
    const reply = await this.reply(response, decision === "unreachable");
    const asked = this.asked.slice(asks);
    const expectedAsks = server.hosted && server.introduced && answering ? 1 : 0;
    check(
      asked.length === expectedAsks && asked.every((entry) => entry.user === user && entry.keyId === server.keyId),
      "billing-asks-the-server-live",
      () => `${user} on ${server.keyId}/${tenant}: asked ${JSON.stringify(asked)}, expected ${expectedAsks}`,
    );
    if (this.stripe.outage) return;
    const created = {
      customers: [...this.stripe.customers.values()].slice(before.customers),
      checkouts: [...this.stripe.checkouts.values()].slice(before.checkouts),
      portals: this.stripe.portals.slice(before.portals),
    };
    if (decision !== "allowed") {
      const status = { "not-billed": 403, unknown: 404, unreachable: 503, denied: 403 }[decision];
      check(reply.status === status, "billing-refused", () => `${user} on ${server.keyId}/${tenant} (${decision}): ${reply.status} ${JSON.stringify(reply.body)}`);
      check(created.customers.length + created.checkouts.length + created.portals.length === 0, "billing-only-when-allowed", () => JSON.stringify(created));
      check(this.stripe.requests.length === stripeRequests, "no-stripe-before-a-live-billing-manage", () => this.stripe.requests.slice(stripeRequests).join(", "));
      this.labels.add(`billing-${decision}`);
      return;
    }
    this.labels.add("billing-allowed");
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
    const before = new Map(this.servers.map((server) => [server.keyId, new Map(this.present(server).map((tenant) => [tenant.id, this.limitOf(server, tenant.id)]))]));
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
      for (const tenant of this.present(server)) {
        const limit = this.limitOf(server, tenant.id);
        const previous = before.get(server.keyId)?.get(tenant.id);
        if (previous === FREE_DEVICES && limit === null) this.labels.add("limit-lifted");
        if (previous === null && limit === FREE_DEVICES) this.labels.add("limit-restored");
      }
    }
  }

  private async cron() {
    const healthy = !this.stripe.outage;
    const meterStart = this.stripe.meterEvents.length;
    const missing = this.servers.flatMap((server) =>
      server.hosted && server.connected
        ? this.billingRows().filter((row) => row.server_key === server.keyId && this.liveInStripe(row.stripe_customer_id).length === 1 && !this.present(server).some((tenant) => tenant.id === row.tenant_id))
        : [],
    );
    await this.services.dailyCron();
    await this.settle();
    this.labels.add("cron");
    for (const [route, at] of this.routes) {
      if (at >= this.now - ROUTE_MAX_AGE) continue;
      this.routes.delete(route);
      this.labels.add("route-expired");
    }
    if (!healthy) return;
    for (const row of this.billingRows()) {
      const live = this.liveInStripe(row.stripe_customer_id);
      check(live.length <= 1, "one-live-subscription-per-tenant", () => `${row.tenant_id}: ${live.map((subscription) => subscription.id).join(", ")}`);
      const current = row.stripe_subscription_id ? this.stripe.subscriptions.get(row.stripe_subscription_id) : undefined;
      const expected = live[0] ?? current;
      check(row.stripe_subscription_id === (expected?.id ?? null) && row.subscription_status === (expected?.status ?? null), "cron-resyncs-subscriptions", () => `D1 ${JSON.stringify(row)}, Stripe ${expected?.id} ${expected?.status}`);
    }
    const expected = new Map<string, number>();
    for (const server of this.servers) {
      if (!server.hosted || !server.connected) continue;
      for (const tenant of this.present(server)) {
        const row = this.billingRow(server, tenant.id);
        if (!row?.stripe_customer_id || !this.liveInD1(server, tenant.id)) continue;
        expected.set(row.stripe_customer_id, Math.max(0, (server.devices.get(tenant.id) ?? 0) - FREE_DEVICES));
      }
    }
    for (const row of missing) {
      check(this.liveInStripe(row.stripe_customer_id).length === 1, "cron-never-cancels-a-tenant-missing-from-usage", () => JSON.stringify(row));
      this.labels.add("subscribed-missing-from-usage");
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
      .prepare("SELECT server_key, tenant_id, stripe_customer_id, stripe_subscription_id, subscription_status FROM tenant_billing ORDER BY server_key, tenant_id")
      .all()
      .map((row) => ({
        server_key: String(row.server_key),
        tenant_id: String(row.tenant_id),
        stripe_customer_id: String(row.stripe_customer_id),
        stripe_subscription_id: row.stripe_subscription_id === null ? null : String(row.stripe_subscription_id),
        subscription_status: row.subscription_status === null ? null : String(row.subscription_status),
      }));
  }

  private billingRow(server: ServerModel, tenant: string) {
    return this.billingRows().find((row) => row.server_key === server.keyId && row.tenant_id === tenant);
  }

  private limitsVersion(server: ServerModel) {
    const row = this.db.prepare("SELECT limits_version FROM servers WHERE key_id = ?1").get(server.keyId) as { limits_version: number } | undefined;
    return row?.limits_version ?? 0;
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
    const holders = new Map(this.billingRows().map((row) => [row.stripe_customer_id, row] as const));
    for (const customer of this.stripe.customers.values()) {
      const row = holders.get(customer.id);
      check(row !== undefined && customer.metadata.server_key === row.server_key && customer.metadata.tenant_id === row.tenant_id, "every-customer-is-a-tenant", () => `${customer.id} ${JSON.stringify(customer.metadata)}`);
    }
    const routes = this.db
      .prepare("SELECT account_id, server_key FROM account_servers")
      .all()
      .map((row) => routeOf(USERS.find((user) => this.users[user] === row.account_id) ?? fail("routes-only-for-accounts", String(row.account_id)), String(row.server_key)))
      .sort();
    check(JSON.stringify(routes) === JSON.stringify(sorted(this.routes.keys())), "routes-only-from-fresh-sign-ins", () => `${JSON.stringify(routes)} vs ${JSON.stringify(sorted(this.routes.keys()))}`);
    for (const server of this.servers) {
      const row = this.db.prepare("SELECT origin FROM servers WHERE key_id = ?1").get(server.keyId) as { origin: string | null } | undefined;
      if (!server.introduced) {
        check(row === undefined, "servers-appear-on-connect", () => JSON.stringify(row));
        continue;
      }
      check(row?.origin === server.origin, "origin-from-hello", () => JSON.stringify(row));
      if (server.hosted && server.connected) {
        for (const tenant of this.present(server)) {
          const expected = this.expectedLimit(server, tenant.id);
          const stored = this.limitOf(server, tenant.id);
          check(stored === expected, "hosted-limit-follows-subscription", () => `${tenant.id}: server has ${JSON.stringify(server.limits)}, expected ${expected}`);
        }
      }
      if (!server.hosted && server.connected) check((server.limits?.limit ?? null) === null, "self-hosted-never-limited", () => JSON.stringify(server.limits));
    }
  }

  snapshot() {
    return {
      now: this.now,
      servers: this.servers.map((server) => ({ connected: server.connected, tenants: this.present(server).length, limits: server.limits })),
      routes: sorted(this.routes.keys()),
      billing: this.billingRows().map((row) => row.subscription_status),
      stripe: [...this.stripe.subscriptions.values()].map((subscription) => subscription.status),
      queuedWebhooks: this.stripe.events.length,
    };
  }
}
