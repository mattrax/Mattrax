import { Effect, Layer } from "effect";
import type { Clock } from "effect";
import Stripe from "stripe";
import { createServicesApp } from "../src/services/app";
import type { ServicesApp } from "../src/services/app";
import { attestationMessage } from "../src/services/attestation";
import { DAY, HOUR } from "../src/services/common";
import { BurstLimit, Entropy, KeyAudit, Mailer, ServicesConfig, Vendor, VendorTrust } from "../src/services/platform";
import {
  HEADER_KEY_ID,
  HEADER_REQUEST_ID,
  HEADER_TIMESTAMP,
  authorizationHeader,
  bytesToBase64Url,
  canonicalRequest,
  sha256HexBytes,
} from "../src/services/signing";
import { StripeClient } from "../src/services/stripe";
import { Database } from "../src/services/store";
import { migratedDatabase, sqliteD1 } from "../src/services/test-d1";
import { FakeStripe, isLiveStatus } from "./fake-stripe";

type JsonValue = string | number | boolean | null | JsonValue[] | { [key: string]: JsonValue };
type JsonObject = { [key: string]: JsonValue };

export const PUBLIC_URL = "https://mattrax.app";
export const PLATFORM_ORIGIN = "https://manage.mattrax.test";
const START = Date.UTC(2027, 0, 20, 9, 0, 0) / 1000;
const WEBHOOK_SECRET = "whsec_services_model";
const APPROVAL_TTL = 30 * 60;
const BILLABLE_WINDOW = 35 * DAY;
const ORPHAN_GRACE = 72 * HOUR;

export const USERS = ["alice", "bob", "carol"] as const;
export type UserName = (typeof USERS)[number];
export type OrgName = "acme" | "personal";
export type Role = "owner" | "admin" | "member";

export const SERVERS = [
  { origin: "https://pki.contoso.test", tenantId: "contoso", tenantName: "Contoso", hosted: false },
  { origin: "https://mdm.fabrikam.test", tenantId: "fabrikam", tenantName: "Fabrikam", hosted: false },
  { origin: PLATFORM_ORIGIN, tenantId: "northwind", tenantName: "Northwind", hosted: true },
  { origin: PLATFORM_ORIGIN, tenantId: "tailspin", tenantName: "Tailspin", hosted: true },
] as const;
const KEYS_PER_SERVER = 2;

export const DEVICE_COUNTS = [0, 4, 5, 6, 9, 15] as const;
export const APNS_EXPIRY = ["none", "expired", "soon", "month", "later"] as const;
export const ADVANCE = [HOUR, DAY, 3 * DAY + HOUR, 31 * DAY] as const;
export const SUBSCRIPTION_STATUSES = ["active", "past_due", "unpaid", "canceled"] as const;

export type Action =
  | { readonly kind: "approve"; readonly user: UserName; readonly org: OrgName; readonly server: number }
  | { readonly kind: "checkout"; readonly checkout: number; readonly pay: boolean }
  | { readonly kind: "returnFromCheckout"; readonly checkout: number }
  | { readonly kind: "finish"; readonly approval: number; readonly user: UserName }
  | { readonly kind: "complete"; readonly approval: number; readonly signer: number; readonly code: "latest" | "stale"; readonly attest: boolean }
  | { readonly kind: "completeRace"; readonly approval: number }
  | { readonly kind: "heartbeat"; readonly link: number; readonly devices: number; readonly apns: (typeof APNS_EXPIRY)[number] }
  | { readonly kind: "apnsSign"; readonly link: number }
  | { readonly kind: "unlink"; readonly link: number }
  | { readonly kind: "revoke"; readonly link: number; readonly user: UserName }
  | { readonly kind: "listLinks"; readonly user: UserName; readonly org: OrgName }
  | { readonly kind: "addBilling"; readonly user: UserName }
  | { readonly kind: "invite"; readonly user: UserName; readonly role: "admin" | "member" }
  | { readonly kind: "accept"; readonly user: UserName }
  | { readonly kind: "changeRole"; readonly user: UserName; readonly role: "admin" | "member" }
  | { readonly kind: "removeMember"; readonly user: UserName }
  | { readonly kind: "deleteOrg" }
  | { readonly kind: "rekey"; readonly server: number }
  | { readonly kind: "webhook"; readonly event: string; readonly mode: "deliver" | "duplicate" | "drop" }
  | { readonly kind: "subscriptionStatus"; readonly subscription: string; readonly status: (typeof SUBSCRIPTION_STATUSES)[number] }
  | { readonly kind: "stripeOutage"; readonly on: boolean }
  | { readonly kind: "repriceAndDeploy" }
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

interface ServerKey {
  readonly pair: CryptoKeyPair;
  readonly publicKey: Uint8Array<ArrayBuffer>;
  readonly base64: string;
  readonly sha256: string;
}

interface Keys {
  readonly servers: ServerKey[][];
  readonly platform: { readonly pair: CryptoKeyPair; readonly keyId: string; readonly publicKey: string };
  readonly vendor: CryptoKeyPair;
}

const mlDsaKey = async (): Promise<ServerKey> => {
  const pair = (await crypto.subtle.generateKey({ name: "ML-DSA-65" }, true, ["sign", "verify"])) as CryptoKeyPair;
  const publicKey = new Uint8Array(await crypto.subtle.exportKey("raw-public" as "raw", pair.publicKey));
  return { pair, publicKey, base64: Buffer.from(publicKey).toString("base64"), sha256: await sha256HexBytes(publicKey) };
};

let keys: Promise<Keys> | undefined;
const loadKeys = () =>
  (keys ??= (async () => {
    const servers = await Promise.all(SERVERS.map(() => Promise.all(Array.from({ length: KEYS_PER_SERVER }, mlDsaKey))));
    const platform = await mlDsaKey();
    const vendor = await crypto.subtle.generateKey(
      { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256", modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]) },
      true,
      ["sign", "verify"],
    );
    return { servers, platform: { pair: platform.pair, keyId: "platform:model", publicKey: platform.base64 }, vendor };
  })());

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

interface SentMail {
  readonly to: string;
  readonly subject: string;
  readonly text: string;
  readonly at: number;
}

interface ApprovalModel {
  readonly id: string | null;
  readonly user: UserName;
  readonly organizationId: string;
  readonly server: number;
  readonly key: ServerKey;
  readonly hosted: boolean;
  readonly expiresAt: number;
  readonly codes: string[];
  linkId: string | null;
}

interface LinkModel {
  readonly id: string;
  readonly server: number;
  readonly key: ServerKey;
  readonly organizationId: string;
  readonly hosted: boolean;
}

interface CheckoutModel {
  readonly session: string;
  readonly user: UserName;
  readonly approvalId: string | null;
  state: "open" | "paid" | "abandoned";
  returned: boolean;
}

interface HeartbeatModel {
  readonly at: number;
  readonly devices: number;
}

interface LinkRow {
  id: string;
  organization_id: string;
  hosted: number;
  status: string;
  approved_at: number;
  last_heartbeat_at: number | null;
  active_devices: number;
  apns_expires_at: number | null;
  apns_notice_sent: string;
}

interface SubscriptionRow {
  id: string;
  referenceId: string;
  stripeCustomerId: string | null;
  stripeSubscriptionId: string | null;
  status: string;
}

interface Reply {
  readonly status: number;
  readonly body: JsonObject | null;
  readonly headers: Headers;
}

const isJsonObject = (value: unknown): value is JsonObject => typeof value === "object" && value !== null && !Array.isArray(value);

const parseObject = (text: string): JsonObject | null => {
  try {
    const value: unknown = JSON.parse(text);
    return isJsonObject(value) ? value : null;
  } catch {
    return null;
  }
};

const date = (seconds: number) => new Date(seconds * 1000).toISOString().slice(0, 10);
const month = (seconds: number) => new Date(seconds * 1000).toISOString().slice(0, 7);
const emailOf = (user: UserName) => `${user}@example.com`;

/**
 * One Cloud Services deployment for one trial: the real Worker app from
 * `createServicesApp` over an in-memory D1, with the trial's clock and
 * randomness, and Stripe and SES stood in at their HTTP boundaries.
 */
export class ServicesWorld {
  now = START;
  readonly labels = new Set<string>();
  readonly mail: SentMail[] = [];
  readonly approvals: ApprovalModel[] = [];
  readonly links: LinkModel[] = [];
  readonly checkouts: CheckoutModel[] = [];
  readonly heartbeats = new Map<string, HeartbeatModel>();
  readonly invitations = new Map<UserName, string>();
  readonly serverKey = SERVERS.map(() => 0);
  readonly organizations = { acme: "", personal: {} as Record<UserName, string> };
  private readonly revoked = new Set<string>();
  private readonly cookies = new Map<UserName, Map<string, string>>();
  private readonly pending: Promise<unknown>[] = [];
  private requests = 0;
  private build: (() => ServicesApp) | null = null;
  repriced = false;

  private constructor(
    readonly db: ReturnType<typeof migratedDatabase>,
    readonly stripe: FakeStripe,
    private readonly keys: Keys,
    private readonly webhookSigner: Stripe,
    private app: ServicesApp | null,
  ) {}

  static async open(seed: number): Promise<ServicesWorld> {
    const keys = await loadKeys();
    const db = migratedDatabase();
    const random = seededRandom(seed);
    const schedule = seededRandom(seed ^ 0x5b_d1_e9_95);
    const roundTrip = async () => {
      for (let turns = Math.floor(schedule() * 4); turns > 0; turns -= 1) await new Promise<void>((resolve) => {
        setImmediate(resolve);
      });
    };
    let world: ServicesWorld | null = null;
    const now = () => world?.now ?? START;
    const fake = new FakeStripe(now);
    world = new ServicesWorld(db, fake, keys, new Stripe("sk_test_signer"), null);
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
          Content: { Simple: { Subject: { Data: string }; Body: { Text: { Data: string } } } };
        };
        self.mail.push({
          to: body.Destination.ToAddresses[0] ?? "",
          subject: body.Content.Simple.Subject.Data,
          text: body.Content.Simple.Body.Text.Data,
          at: now(),
        });
        return Response.json({ MessageId: `ses-${self.mail.length}` });
      },
    };
    const build = () => {
      const stripe = new Stripe("sk_test_services_model", { httpClient: Stripe.createFetchHttpClient(fake.fetch) });
      return createServicesApp({
      infrastructure: Layer.mergeAll(
        Layer.succeed(Database, sqliteD1(db, { roundTrip })),
        Layer.succeed(ServicesConfig, {
          publicUrl: PUBLIC_URL,
          appleTeamId: "TEAM123456",
          operatorEmail: "ops@mattrax.app",
          vendorKeyArn: "in-memory",
          platformKeys: { [PLATFORM_ORIGIN]: { keyId: keys.platform.keyId, publicKey: keys.platform.publicKey } },
        }),
        Layer.succeed(Entropy, { bytes: (length: number) => Uint8Array.from({ length }, () => Math.floor(random() * 256)) }),
        Layer.succeed(StripeClient, stripe),
        Mailer.layerSes(ses),
        Vendor.layerMemory(keys.vendor),
        KeyAudit.layerNone,
        VendorTrust.layerApple,
        Layer.succeed(BurstLimit, { allow: () => Effect.succeed(true) }),
      ),
      authDatabase: db,
      stripe,
      publicUrl: PUBLIC_URL,
      secret: "services-model-secret-0123456789abcdef",
      stripeWebhookSecret: WEBHOOK_SECRET,
      rateLimit: async () => true,
      waitUntil: (promise) => {
        self.pending.push(promise);
      },
      clock,
      quiet: true,
    });
    };
    world.build = build;
    world.app = build();
    for (const user of USERS) await world.signIn(user);
    for (const user of USERS) {
      const row = db.prepare("SELECT organizationId FROM member WHERE userId = ?1 AND role = 'owner'").get(world.userId(user)) as
        | { organizationId: string }
        | undefined;
      world.organizations.personal[user] = row?.organizationId ?? fail("setup", `${user} has no personal organisation`);
    }
    const acme = await world.call("/services/auth/organization/create", { method: "POST", user: "alice", body: { name: "Acme", slug: "acme" } });
    check(acme.status === 200 && typeof acme.body?.id === "string", "setup", () => `creating Acme returned ${JSON.stringify(acme)}`);
    world.organizations.acme = String(acme.body?.id);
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

  userId(user: UserName): string {
    const row = this.db.prepare("SELECT id FROM user WHERE email = ?1").get(emailOf(user)) as { id: string } | undefined;
    return row?.id ?? fail("setup", `${user} has no account`);
  }

  orgId(user: UserName, org: OrgName) {
    return org === "acme" ? this.organizations.acme : this.organizations.personal[user];
  }

  roleOf(user: UserName, organizationId: string): Role | null {
    const row = this.db.prepare("SELECT role FROM member WHERE organizationId = ?1 AND userId = ?2").get(organizationId, this.userId(user)) as
      | { role: Role }
      | undefined;
    return row?.role ?? null;
  }

  private async call(
    path: string,
    options: { method?: string; user?: UserName; body?: unknown; origin?: boolean } = {},
  ): Promise<Reply> {
    const method = options.method ?? "GET";
    const headers = new Headers({ "cf-connecting-ip": "203.0.113.7" });
    if (options.user) {
      const jar = this.cookies.get(options.user);
      if (jar && jar.size > 0) headers.set("cookie", [...jar].map(([name, value]) => `${name}=${value}`).join("; "));
    }
    if (options.body !== undefined) headers.set("content-type", "application/json");
    if (method !== "GET" && options.origin !== false) headers.set("origin", PUBLIC_URL);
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

  private async reply(response: Response, unavailableAllowed = false): Promise<Reply> {
    await this.settle();
    const text = await response.text();
    const body = parseObject(text);
    const documented = unavailableAllowed && response.status === 503 && body?.code === "services_unavailable";
    check(response.status < 500 || this.stripe.outage || documented, "no-5xx-without-cause", () => `${response.status} ${text.slice(0, 300)}`);
    return { status: response.status, body, headers: response.headers };
  }

  private async signedRequest(method: "POST" | "DELETE", path: string, body: unknown, keyId: string, key: ServerKey, unavailableAllowed = false) {
    this.requests += 1;
    const text = body === undefined ? "" : JSON.stringify(body);
    const timestamp = String(this.now);
    const requestId = `req_model_${this.requests}`;
    const bodySha256 = await sha256HexBytes(new TextEncoder().encode(text));
    const canonical = canonicalRequest({ method, target: path, timestamp, requestId, bodySha256, keyId });
    const signature = new Uint8Array(await crypto.subtle.sign({ name: "ML-DSA-65" }, key.pair.privateKey, new TextEncoder().encode(canonical)));
    const headers = new Headers({
      [HEADER_KEY_ID]: keyId,
      [HEADER_REQUEST_ID]: requestId,
      [HEADER_TIMESTAMP]: timestamp,
      authorization: authorizationHeader(signature),
    });
    if (body !== undefined) headers.set("content-type", "application/json");
    const response = await this.services.handle(
      new Request(`${PUBLIC_URL}${path}`, { method, headers, ...(body === undefined ? null : { body: text }) }),
    );
    return this.reply(response, unavailableAllowed);
  }

  async signIn(user: UserName) {
    const email = emailOf(user);
    const sent = await this.call("/services/auth/email-otp/send-verification-otp", { method: "POST", body: { email, type: "sign-in" } });
    check(sent.status === 200, "sign-in", () => `sending ${user}'s code returned ${JSON.stringify(sent)}`);
    const message = this.mail.findLast((mail) => mail.to === email);
    const otp = message ? /\b(\d{8})\b/.exec(message.text)?.[1] : undefined;
    check(otp !== undefined, "sign-in", () => `no sign-in code reached ${email}`);
    const signedIn = await this.call("/services/auth/sign-in/email-otp", { method: "POST", user, body: { email, otp } });
    check(signedIn.status === 200, "sign-in", () => `signing ${user} in returned ${JSON.stringify(signedIn)}`);
  }

  private linkRows(): LinkRow[] {
    return this.db
      .prepare(
        "SELECT id, organization_id, hosted, status, approved_at, last_heartbeat_at, active_devices, apns_expires_at, apns_notice_sent FROM tenant_links ORDER BY id",
      )
      .all()
      .map((row) => ({
        id: String(row.id),
        organization_id: String(row.organization_id),
        hosted: Number(row.hosted),
        status: String(row.status),
        approved_at: Number(row.approved_at),
        last_heartbeat_at: row.last_heartbeat_at === null ? null : Number(row.last_heartbeat_at),
        active_devices: Number(row.active_devices),
        apns_expires_at: row.apns_expires_at === null ? null : Number(row.apns_expires_at),
        apns_notice_sent: String(row.apns_notice_sent),
      }));
  }

  private linkRow(id: string): LinkRow {
    return this.linkRows().find((row) => row.id === id) ?? fail("link-exists", `${id} is missing from tenant_links`);
  }

  private subscriptionRows(organizationId?: string): SubscriptionRow[] {
    const rows = this.db
      .prepare("SELECT id, referenceId, stripeCustomerId, stripeSubscriptionId, status FROM subscription ORDER BY id")
      .all()
      .map(
        (row): SubscriptionRow => ({
          id: String(row.id),
          referenceId: String(row.referenceId),
          stripeCustomerId: row.stripeCustomerId === null ? null : String(row.stripeCustomerId),
          stripeSubscriptionId: row.stripeSubscriptionId === null ? null : String(row.stripeSubscriptionId),
          status: String(row.status),
        }),
      );
    return organizationId === undefined ? rows : rows.filter((row) => row.referenceId === organizationId);
  }

  /** Whether the organisation pays, as Stripe itself has it, for the customers D1 knows. */
  paying(organizationId: string) {
    return this.liveInD1(organizationId) || this.liveStripeSubscriptions(organizationId).length > 0;
  }

  liveInD1(organizationId: string) {
    return this.subscriptionRows(organizationId).some((row) => isLiveStatus(row.status));
  }

  /** The spec's billable devices: Σ max(0, devices − 5) over active hosted links heard from within 35 days. */
  billable(organizationId: string) {
    let total = 0;
    for (const row of this.linkRows()) {
      if (row.organization_id !== organizationId || row.hosted !== 1 || row.status !== "active") continue;
      const heartbeat = this.heartbeats.get(row.id);
      if (!heartbeat || heartbeat.at < this.now - BILLABLE_WINDOW) continue;
      total += Math.max(0, heartbeat.devices - 5);
    }
    return total;
  }

  private hasFreshHostedLink(organizationId: string) {
    return this.linkRows().some((row) => {
      const heartbeat = this.heartbeats.get(row.id);
      return row.organization_id === organizationId && row.hosted === 1 && row.status === "active" && heartbeat !== undefined && heartbeat.at >= this.now - BILLABLE_WINDOW;
    });
  }

  private expectedBilling(link: LinkModel) {
    const live = this.liveInD1(link.organizationId);
    if (link.hosted) {
      if (this.billable(link.organizationId) === 0) return "free";
      return live ? "active" : "none";
    }
    return live ? "active" : "lapsed";
  }

  private keyLinked(key: ServerKey) {
    return this.links.some((link) => link.key === key);
  }

  /** The actions possible now, valid and invalid, in a fixed order for the seed's choice tape. */
  choices(): WeightedAction[] {
    const out: WeightedAction[] = [];
    const add = (action: Action, weight = 1) => out.push({ action, weight });
    for (const [user, org] of [["alice", "acme"], ["bob", "acme"], ["carol", "acme"], ["bob", "personal"]] as const) {
      const allowed = this.roleOf(user, this.orgId(user, org)) === "owner" || this.roleOf(user, this.orgId(user, org)) === "admin";
      SERVERS.forEach((_, server) => {
        if (allowed) add({ kind: "approve", user, org, server }, 2);
        else if (server === 0) add({ kind: "approve", user, org, server });
      });
    }
    this.checkouts.forEach((checkout, index) => {
      if (checkout.state === "open") {
        add({ kind: "checkout", checkout: index, pay: true }, 4);
        add({ kind: "checkout", checkout: index, pay: false });
      }
      if (checkout.state === "paid" && !checkout.returned) add({ kind: "returnFromCheckout", checkout: index }, 2);
    });
    this.approvals.forEach((approval, index) => {
      if (approval.id) {
        add({ kind: "finish", approval: index, user: approval.user }, 6);
        add({ kind: "finish", approval: index, user: approval.user === "carol" ? "bob" : "carol" });
      }
      if (approval.codes.length === 0) return;
      add({ kind: "complete", approval: index, signer: approval.server, code: "latest", attest: true }, 6);
      add({ kind: "complete", approval: index, signer: (approval.server + 1) % SERVERS.length, code: "latest", attest: true });
      if (approval.hosted) add({ kind: "complete", approval: index, signer: approval.server, code: "latest", attest: false });
      if (approval.codes.length > 1) add({ kind: "complete", approval: index, signer: approval.server, code: "stale", attest: true });
      add({ kind: "completeRace", approval: index }, 2);
    });
    this.links.forEach((link, index) => {
      DEVICE_COUNTS.forEach((devices, slot) => {
        if (link.hosted || slot % 2 === 0) add({ kind: "heartbeat", link: index, devices, apns: APNS_EXPIRY[(slot + index) % APNS_EXPIRY.length] ?? "none" });
      });
      add({ kind: "apnsSign", link: index });
      add({ kind: "unlink", link: index });
      for (const user of USERS) add({ kind: "revoke", link: index, user });
    });
    for (const user of USERS) add({ kind: "listLinks", user, org: "acme" });
    if (!this.liveInD1(this.organizations.acme)) {
      add({ kind: "addBilling", user: "alice" }, 2);
      add({ kind: "addBilling", user: "bob" });
    }
    for (const user of ["bob", "carol"] as const) {
      const role = this.roleOf(user, this.organizations.acme);
      if (role === null && !this.invitations.has(user)) {
        add({ kind: "invite", user, role: "admin" }, 2);
        add({ kind: "invite", user, role: "member" }, 2);
      }
      if (this.invitations.has(user)) add({ kind: "accept", user }, 3);
      if (role !== null) {
        add({ kind: "changeRole", user, role: role === "admin" ? "member" : "admin" });
        add({ kind: "removeMember", user });
      }
    }
    const acmeActive = this.linkRows().some((row) => row.organization_id === this.organizations.acme && row.status === "active");
    if (acmeActive || this.liveStripeSubscriptions(this.organizations.acme).length > 0) add({ kind: "deleteOrg" });
    SERVERS.forEach((_, server) => {
      const key = this.keys.servers[server]?.[this.serverKey[server] ?? 0];
      if (key && this.keyLinked(key)) add({ kind: "rekey", server });
    });
    for (const event of this.stripe.events) {
      add({ kind: "webhook", event: event.id, mode: "deliver" }, 3);
      add({ kind: "webhook", event: event.id, mode: "duplicate" });
      add({ kind: "webhook", event: event.id, mode: "drop" });
    }
    for (const subscription of this.stripe.subscriptions.values()) {
      if (subscription.status === "canceled") continue;
      for (const status of SUBSCRIPTION_STATUSES) {
        if (status !== subscription.status) add({ kind: "subscriptionStatus", subscription: subscription.id, status }, status === "active" ? 1 : 2);
      }
    }
    if (!this.repriced) add({ kind: "repriceAndDeploy" });
    add({ kind: "stripeOutage", on: !this.stripe.outage }, this.stripe.outage ? 4 : 1);
    for (const seconds of ADVANCE) add({ kind: "advance", seconds }, 2);
    add({ kind: "cron" }, 8);
    return out;
  }

  async apply(action: Action): Promise<void> {
    switch (action.kind) {
      case "approve":
        return this.approve(action.user, action.org, action.server);
      case "checkout":
        return this.checkout(action.checkout, action.pay);
      case "returnFromCheckout":
        return this.returnFromCheckout(action.checkout);
      case "finish":
        return this.finish(action.approval, action.user);
      case "complete":
        return this.complete(action.approval, action.signer, action.code, action.attest);
      case "completeRace":
        return this.completeRace(action.approval);
      case "heartbeat":
        return this.heartbeat(action.link, action.devices, action.apns);
      case "apnsSign":
        return this.apnsSign(action.link);
      case "unlink":
        return this.unlink(action.link);
      case "revoke":
        return this.revoke(action.link, action.user);
      case "listLinks":
        return this.listLinks(action.user, action.org);
      case "addBilling":
        return this.addBilling(action.user);
      case "invite":
        return this.invite(action.user, action.role);
      case "accept":
        return this.accept(action.user);
      case "changeRole":
        return this.changeRole(action.user, action.role);
      case "removeMember":
        return this.removeMember(action.user);
      case "deleteOrg":
        return this.deleteOrg();
      case "rekey":
        this.serverKey[action.server] = ((this.serverKey[action.server] ?? 0) + 1) % KEYS_PER_SERVER;
        return;
      case "webhook":
        return this.webhook(action.event, action.mode);
      case "subscriptionStatus":
        this.stripe.setStatus(action.subscription, action.status);
        return;
      case "repriceAndDeploy":
        this.stripe.repriceSelfHosted();
        this.repriced = true;
        this.app = this.build?.() ?? fail("setup", "the app cannot be rebuilt");
        this.labels.add("repriced");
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

  private async approve(user: UserName, org: OrgName, server: number) {
    const target = SERVERS[server] ?? fail("approve", `no server ${server}`);
    const organizationId = this.orgId(user, org);
    const key = this.keys.servers[server]?.[this.serverKey[server] ?? 0] ?? fail("approve", "no key");
    const role = this.roleOf(user, organizationId);
    const live = this.paying(organizationId);
    const reply = await this.call("/services/api/v1/link-approvals", {
      method: "POST",
      user,
      body: {
        organization_id: organizationId,
        origin: target.origin,
        tenant_id: target.tenantId,
        name: target.tenantName,
        key_sha256: key.sha256,
        requested_by: "admin@example.com",
        state: `state-${this.requests}`,
      },
    });
    if (role !== "owner" && role !== "admin") {
      check(reply.status === 404, "approval-requires-owner-or-admin", () => `${user} (${role}) approved: ${JSON.stringify(reply)}`);
      this.labels.add("approval-refused");
      return;
    }
    if (reply.status >= 500) return;
    const draft = this.db.prepare("SELECT id, expires_at, created_at FROM link_approvals ORDER BY rowid DESC LIMIT 1").get() as
      | { id: string; expires_at: number; created_at: number }
      | undefined;
    check(draft?.created_at === this.now && draft.expires_at === this.now + APPROVAL_TTL, "drafts-use-the-clock", () => JSON.stringify(draft));
    if (target.hosted || live) {
      const redirect = typeof reply.body?.redirect === "string" ? new URL(reply.body.redirect) : null;
      check(reply.status === 200 && redirect !== null, "approval-issues-code", () => `expected a callback redirect, got ${JSON.stringify(reply)}`);
      check(redirect?.origin === target.origin && redirect.pathname === "/services/link/callback", "approval-redirects-to-server", () => String(redirect));
      this.approvals.push({
        id: null,
        user,
        organizationId,
        server,
        key,
        hosted: target.hosted,
        expiresAt: this.now + APPROVAL_TTL,
        codes: [redirect?.searchParams.get("code") ?? ""],
        linkId: null,
      });
      return;
    }
    check(reply.status === 200 && typeof reply.body?.checkout_url === "string", "self-hosted-without-subscription-checks-out", () => JSON.stringify(reply));
    const session = [...this.stripe.checkouts.values()].find((candidate) => candidate.url === reply.body?.checkout_url) ?? fail("checkout-exists", "no session");
    const callback = new URL(new URL(session.success_url).searchParams.get("callbackURL") ?? "", PUBLIC_URL);
    const approvalId = callback.searchParams.get("approval");
    check(approvalId === draft?.id, "checkout-returns-to-draft", () => `${session.success_url} does not name ${draft?.id}`);
    check(
      session.lineItems.some((line) => this.stripe.priceById(line.price)?.recurring.usage_type === "licensed" && line.quantity === 1),
      "self-hosted-checkout-shows-price",
      () => JSON.stringify(session.lineItems),
    );
    this.labels.add("checkout-started");
    this.approvals.push({ id: approvalId, user, organizationId, server, key, hosted: false, expiresAt: this.now + APPROVAL_TTL, codes: [], linkId: null });
    this.checkouts.push({ session: session.id, user, approvalId, state: "open", returned: false });
  }

  private async checkout(index: number, pay: boolean) {
    const checkout = this.checkouts[index] ?? fail("checkout", `no checkout ${index}`);
    if (pay) {
      const subscription = this.stripe.completeCheckout(checkout.session);
      check(subscription !== null, "checkout-completes", () => checkout.session);
      checkout.state = "paid";
      this.labels.add("checkout-paid");
    } else {
      this.stripe.abandonCheckout(checkout.session);
      checkout.state = "abandoned";
    }
  }

  private async returnFromCheckout(index: number) {
    const checkout = this.checkouts[index] ?? fail("checkout", `no checkout ${index}`);
    const session = this.stripe.checkouts.get(checkout.session) ?? fail("checkout", "missing session");
    const url = new URL(session.success_url);
    const reply = await this.call(`${url.pathname}${url.search}`, { user: checkout.user });
    checkout.returned = true;
    check(reply.status === 302, "checkout-return-redirects", () => JSON.stringify(reply));
  }

  private async finish(index: number, user: UserName) {
    const approval = this.approvals[index] ?? fail("finish", `no approval ${index}`);
    const reply = await this.call(`/services/api/v1/link-approvals/${approval.id}/finish`, { method: "POST", user });
    if (user !== approval.user) {
      check(reply.status === 404, "finish-only-by-approver", () => JSON.stringify(reply));
      return;
    }
    if (approval.linkId) {
      check(reply.status === 409 && reply.body?.code === "approval_completed", "finish-after-completion", () => JSON.stringify(reply));
      return;
    }
    if (approval.expiresAt <= this.now) {
      const deleted = reply.status === 404;
      check(deleted || (reply.status === 409 && reply.body?.code === "approval_expired"), "finish-expired", () => JSON.stringify(reply));
      return;
    }
    if (reply.status === 503 && this.stripe.outage) return;
    if (!approval.hosted && !this.paying(approval.organizationId)) {
      check(reply.status === 402, "finish-needs-subscription", () => JSON.stringify(reply));
      this.labels.add("finish-unpaid");
      return;
    }
    const redirect = typeof reply.body?.redirect === "string" ? new URL(reply.body.redirect) : null;
    check(reply.status === 200 && redirect !== null, "finish-issues-code", () => JSON.stringify(reply));
    approval.codes.push(redirect?.searchParams.get("code") ?? "");
    if (approval.codes.length > 1) this.labels.add("code-reissued");
  }

  private completion(approval: ApprovalModel, signer: number, code: string, attest: boolean) {
    const server = SERVERS[signer] ?? fail("complete", `no server ${signer}`);
    const key = signer === approval.server ? approval.key : (this.keys.servers[signer]?.[this.serverKey[signer] ?? 0] ?? fail("complete", "no key"));
    const body: JsonObject = { code, public_key: key.base64, origin: server.origin, tenant_id: server.tenantId };
    return { key, body, server, attest };
  }

  private async sendCompletion(input: ReturnType<ServicesWorld["completion"]>) {
    const body = { ...input.body };
    if (input.server.hosted && input.attest) {
      const signature = new Uint8Array(
        await crypto.subtle.sign(
          { name: "ML-DSA-65" },
          this.keys.platform.pair.privateKey,
          new TextEncoder().encode(
            attestationMessage({ code: String(body.code), origin: String(body.origin), tenantId: String(body.tenant_id), publicKey: String(body.public_key) }),
          ),
        ),
      );
      body.attestation = { key_id: this.keys.platform.keyId, signature: bytesToBase64Url(signature) };
    }
    return this.signedRequest("POST", "/services/api/v1/tenant-links/complete", body, `sha256:${input.key.sha256}`, input.key);
  }

  /** What `complete` must answer, from the drafts the model saw and the spec in part 07. */
  private expectedCompletion(approval: ApprovalModel, signer: number, code: string, attest: boolean) {
    const found = this.approvals.find((candidate) => candidate.codes.at(-1) === code && code !== "");
    if (!found) return { status: 403 } as const;
    const server = SERVERS[signer];
    const key = signer === approval.server ? approval.key : this.keys.servers[signer]?.[this.serverKey[signer] ?? 0];
    const target = SERVERS[found.server];
    if (key !== found.key || server?.origin !== target?.origin || server?.tenantId !== target?.tenantId) return { status: 403 } as const;
    if (found.linkId) return { status: 200, linkId: found.linkId, approval: found } as const;
    if (found.expiresAt <= this.now) return { status: 403 } as const;
    if (found.hosted && !attest) return { status: 401 } as const;
    if (this.keyLinked(found.key)) return { status: 409, code: "link_key_in_use" } as const;
    return { status: 200, linkId: null, approval: found } as const;
  }

  private recordCompletion(expected: ReturnType<ServicesWorld["expectedCompletion"]>, reply: Reply) {
    check(reply.status === expected.status, "complete-answers-by-spec", () => `expected ${JSON.stringify(expected.status)}, got ${JSON.stringify(reply)}`);
    if (expected.status === 409) check(reply.body?.code === expected.code, "complete-answers-by-spec", () => JSON.stringify(reply));
    if (expected.status === 403) this.labels.add("complete-refused");
    if (expected.status !== 200) return;
    const linkId = String(reply.body?.link_id);
    const found = expected.approval;
    if (expected.linkId) {
      check(linkId === expected.linkId, "complete-is-idempotent", () => `retry gave ${linkId}, first gave ${expected.linkId}`);
      this.labels.add("complete-retried");
      return;
    }
    check(reply.body?.organization_id === found.organizationId, "link-joins-approved-org", () => JSON.stringify(reply));
    check(reply.body?.hosted === found.hosted, "link-hosting-from-origin", () => JSON.stringify(reply));
    found.linkId = linkId;
    this.links.push({ id: linkId, server: found.server, key: found.key, organizationId: found.organizationId, hosted: found.hosted });
    this.labels.add(found.hosted ? "hosted-linked" : "self-hosted-linked");
  }

  private async complete(index: number, signer: number, which: "latest" | "stale", attest: boolean) {
    const approval = this.approvals[index] ?? fail("complete", `no approval ${index}`);
    const code = (which === "latest" ? approval.codes.at(-1) : approval.codes.at(-2)) ?? "";
    const expected = this.expectedCompletion(approval, signer, code, attest);
    const reply = await this.sendCompletion(this.completion(approval, signer, code, attest));
    this.recordCompletion(expected, reply);
  }

  private async completeRace(index: number) {
    const approval = this.approvals[index] ?? fail("complete", `no approval ${index}`);
    const code = approval.codes.at(-1) ?? "";
    const expected = this.expectedCompletion(approval, approval.server, code, true);
    const input = this.completion(approval, approval.server, code, true);
    const [first, second] = await Promise.all([this.sendCompletion(input), this.sendCompletion(input)]);
    this.labels.add("concurrent-completion");
    if (!first || !second) return;
    this.recordCompletion(expected, first);
    check(second.status === first.status, "concurrent-completion-agrees", () => `${JSON.stringify(first)} vs ${JSON.stringify(second)}`);
    if (first.status === 200) check(second.body?.link_id === first.body?.link_id, "concurrent-completion-agrees", () => `${String(first.body?.link_id)} vs ${String(second.body?.link_id)}`);
  }

  private link(index: number) {
    return this.links[index] ?? fail("link", `no link ${index}`);
  }

  private async heartbeat(index: number, devices: number, apns: (typeof APNS_EXPIRY)[number]) {
    const link = this.link(index);
    const server = SERVERS[link.server] ?? fail("heartbeat", "no server");
    const revoked = this.linkRow(link.id).status === "revoked";
    const apnsExpiresAt = { none: null, expired: START - DAY, soon: START + 5 * DAY, month: START + 20 * DAY, later: START + 45 * DAY }[apns];
    const reply = await this.signedRequest(
      "POST",
      "/services/api/v1/tenant-links/me/heartbeat",
      { origin: server.origin, version: "1.0.0", active_devices: devices, apns_expires_at: apnsExpiresAt, warnings: [] },
      link.id,
      link.key,
    );
    if (revoked) {
      check(reply.status === 403 && reply.body?.code === "link_revoked", "revoked-link-heartbeat-refused", () => JSON.stringify(reply));
      return;
    }
    check(reply.status === 200, "heartbeat-succeeds", () => JSON.stringify(reply));
    this.heartbeats.set(link.id, { at: this.now, devices });
    const expected = this.expectedBilling(link);
    check(reply.body?.billing_status === expected, "heartbeat-billing-status", () => `expected ${expected}, got ${JSON.stringify(reply.body)}`);
    check(
      (reply.body?.billing_url !== undefined) === (expected === "none" || expected === "lapsed"),
      "heartbeat-billing-url",
      () => JSON.stringify(reply.body),
    );
    this.labels.add(`billing-${expected}`);
  }

  private async apnsSign(index: number) {
    const link = this.link(index);
    const revoked = this.linkRow(link.id).status === "revoked";
    const lapsed = !link.hosted && !this.liveInD1(link.organizationId);
    const reply = await this.signedRequest("POST", "/services/api/v1/tenant-links/me/apns/sign", { csr: "AAAA" }, link.id, link.key, true);
    if (revoked) {
      check(reply.status === 403, "revoked-link-signing-refused", () => JSON.stringify(reply));
      return;
    }
    check((reply.status === 402) === lapsed, "apns-signing-follows-billing", () => `lapsed=${lapsed}, got ${JSON.stringify(reply)}`);
    if (lapsed) this.labels.add("apns-payment-required");
  }

  private async unlink(index: number) {
    const link = this.link(index);
    const reply = await this.signedRequest("DELETE", "/services/api/v1/tenant-links/me", undefined, link.id, link.key);
    check(reply.status === 200, "unlink-is-idempotent", () => JSON.stringify(reply));
    this.revoked.add(link.id);
  }

  private async revoke(index: number, user: UserName) {
    const link = this.link(index);
    const role = this.roleOf(user, link.organizationId);
    const reply = await this.call(`/services/api/v1/links/${link.id}/revoke`, { method: "POST", user });
    if (role !== "owner" && role !== "admin") {
      check(reply.status === 404, "revoke-requires-owner-or-admin", () => `${user} (${role}): ${JSON.stringify(reply)}`);
      return;
    }
    if (link.hosted) {
      check(reply.status === 403 && reply.body?.code === "hosted_link", "hosted-links-not-revocable", () => JSON.stringify(reply));
      this.labels.add("hosted-revoke-refused");
      return;
    }
    check(reply.status === 200 && reply.body?.status === "revoked", "dashboard-revoke", () => JSON.stringify(reply));
    this.revoked.add(link.id);
  }

  private async listLinks(user: UserName, org: OrgName) {
    const organizationId = this.orgId(user, org);
    const role = this.roleOf(user, organizationId);
    const reply = await this.call(`/services/api/v1/orgs/${organizationId}/links`, { user });
    if (role === null) {
      check(reply.status === 404, "links-only-for-members", () => JSON.stringify(reply));
      return;
    }
    check(reply.status === 200, "links-for-members", () => JSON.stringify(reply));
    const listed = (reply.body?.links as unknown[] | undefined)?.length ?? -1;
    const stored = this.linkRows().filter((row) => row.organization_id === organizationId).length;
    check(listed === stored, "links-lists-every-link", () => `listed ${listed}, stored ${stored}`);
    check(reply.body?.billable_devices === this.billable(organizationId), "billable-devices", () => `expected ${this.billable(organizationId)}, got ${String(reply.body?.billable_devices)}`);
  }

  private async addBilling(user: UserName) {
    const organizationId = this.organizations.acme;
    const role = this.roleOf(user, organizationId);
    const paying = this.paying(organizationId);
    const reply = await this.call("/services/auth/subscription/upgrade", {
      method: "POST",
      user,
      body: {
        plan: "services",
        referenceId: organizationId,
        customerType: "organization",
        successUrl: `${PUBLIC_URL}/services/o/${organizationId}/billing`,
        cancelUrl: `${PUBLIC_URL}/services/o/${organizationId}/billing`,
        disableRedirect: true,
      },
    });
    if (role !== "owner" && role !== "admin") {
      check(reply.status >= 400, "add-billing-requires-owner-or-admin", () => `${user} (${role}): ${JSON.stringify(reply)}`);
      return;
    }
    if (this.stripe.outage || paying) {
      check(reply.status >= 400, "add-billing-once", () => `paying=${paying}: ${JSON.stringify(reply)}`);
      if (paying) this.labels.add("add-billing-refused");
      return;
    }
    check(reply.status === 200 && typeof reply.body?.url === "string", "add-billing-checks-out", () => JSON.stringify(reply));
    const session = [...this.stripe.checkouts.values()].find((candidate) => candidate.url === reply.body?.url) ?? fail("checkout-exists", "no session");
    this.checkouts.push({ session: session.id, user, approvalId: null, state: "open", returned: false });
  }

  private async invite(user: UserName, role: "admin" | "member") {
    const reply = await this.call("/services/auth/organization/invite-member", {
      method: "POST",
      user: "alice",
      body: { email: emailOf(user), role, organizationId: this.organizations.acme },
    });
    check(reply.status === 200 && typeof reply.body?.id === "string", "invite", () => JSON.stringify(reply));
    const mail = this.mail.findLast((message) => message.to === emailOf(user) && message.text.includes(`/services/invitations/${String(reply.body?.id)}`));
    check(mail !== undefined, "invitation-email", () => `no invitation email reached ${user}`);
    this.invitations.set(user, String(reply.body?.id));
  }

  private async accept(user: UserName) {
    const invitationId = this.invitations.get(user) ?? fail("accept", "no invitation");
    const reply = await this.call("/services/auth/organization/accept-invitation", { method: "POST", user, body: { invitationId } });
    this.invitations.delete(user);
    check(reply.status === 200, "accept-invitation", () => JSON.stringify(reply));
    check(this.roleOf(user, this.organizations.acme) !== null, "accept-invitation", () => `${user} is not a member after accepting`);
    this.labels.add("member-joined");
  }

  private memberId(user: UserName) {
    const row = this.db.prepare("SELECT id FROM member WHERE organizationId = ?1 AND userId = ?2").get(this.organizations.acme, this.userId(user)) as
      | { id: string }
      | undefined;
    return row?.id ?? fail("member", `${user} is not in Acme`);
  }

  private async changeRole(user: UserName, role: "admin" | "member") {
    const reply = await this.call("/services/auth/organization/update-member-role", {
      method: "POST",
      user: "alice",
      body: { memberId: this.memberId(user), role, organizationId: this.organizations.acme },
    });
    check(reply.status === 200 && this.roleOf(user, this.organizations.acme) === role, "change-role", () => JSON.stringify(reply));
  }

  private async removeMember(user: UserName) {
    const reply = await this.call("/services/auth/organization/remove-member", {
      method: "POST",
      user: "alice",
      body: { memberIdOrEmail: this.memberId(user), organizationId: this.organizations.acme },
    });
    check(reply.status === 200 && this.roleOf(user, this.organizations.acme) === null, "remove-member", () => JSON.stringify(reply));
    this.labels.add("member-removed");
  }

  private async deleteOrg() {
    const organizationId = this.organizations.acme;
    const reply = await this.call("/services/auth/organization/delete", { method: "POST", user: "alice", body: { organizationId } });
    const exists = this.db.prepare("SELECT 1 AS ok FROM organization WHERE id = ?1").get(organizationId) !== undefined;
    check(reply.status >= 400 && exists, "delete-org-blocked", () => `deleting Acme with links or a subscription returned ${JSON.stringify(reply)}`);
    this.labels.add("delete-org-refused");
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
    const signature = await this.webhookSigner.webhooks.generateTestHeaderStringAsync({ payload: event.payload, secret: WEBHOOK_SECRET });
    const response = await this.services.handle(
      new Request(`${PUBLIC_URL}/services/auth/stripe/webhook`, {
        method: "POST",
        headers: { "content-type": "application/json", "stripe-signature": signature },
        body: event.payload,
      }),
    );
    const reply = await this.reply(response);
    check(reply.status === 200, "webhook-accepted", () => `${event.type}: ${JSON.stringify(reply)}`);
  }

  private async cron() {
    const healthy = !this.stripe.outage;
    const before = new Map(this.linkRows().map((row) => [row.id, row]));
    const meterStart = this.stripe.meterEvents.length;
    const noticedBefore = new Set(this.organizationIds().filter((organizationId) => this.deviceLimitNoticed(organizationId)));
    await this.services.dailyCron();
    await this.settle();
    this.labels.add("cron");
    const after = this.linkRows();

    for (const row of after) {
      const previous = before.get(row.id);
      if (previous?.status === "active" && row.status === "revoked") {
        check(
          row.hosted === 0 && row.last_heartbeat_at === null && row.approved_at < this.now - ORPHAN_GRACE,
          "cron-revokes-only-orphans",
          () => JSON.stringify(row),
        );
        this.revoked.add(row.id);
        this.labels.add("cron-revoked-orphan");
      }
      if (row.status === "active" && row.hosted === 0 && row.last_heartbeat_at === null) {
        check(row.approved_at >= this.now - ORPHAN_GRACE, "cron-revokes-orphans", () => `${row.id} approved at ${row.approved_at} is still active`);
      }
    }

    if (healthy) {
      for (const row of this.subscriptionRows()) {
        const stripe =
          (row.stripeSubscriptionId ? this.stripe.subscriptions.get(row.stripeSubscriptionId) : undefined) ??
          [...this.stripe.subscriptions.values()].find((candidate) => candidate.metadata.subscriptionId === row.id);
        if (!stripe) continue;
        check(row.stripeSubscriptionId === stripe.id && row.status === stripe.status, "cron-resyncs-subscriptions", () => `D1 ${JSON.stringify(row)}, Stripe ${stripe.id} ${stripe.status}`);
      }
      for (const organizationId of this.organizationIds()) {
        const subscriptions = this.liveStripeSubscriptions(organizationId);
        if (subscriptions.length === 0) continue;
        const quantity = subscriptions.reduce((total, subscription) => total + this.stripe.selfHostedQuantity(subscription), 0);
        const active = after.filter((row) => row.organization_id === organizationId && row.hosted === 0 && row.status === "active").length;
        check(quantity === active, "self-hosted-quantity", () => `${organizationId} pays for ${quantity} self-hosted links, has ${active}`);
        if (active > 0) this.labels.add("self-hosted-billed");
      }
      const reported = this.stripe.meterEvents.slice(meterStart);
      for (const organizationId of this.organizationIds()) {
        const customer = this.subscriptionRows(organizationId).find((row) => isLiveStatus(row.status) && row.stripeCustomerId)?.stripeCustomerId;
        const event = reported.find((candidate) => candidate.identifier === `${organizationId}:${date(this.now)}`);
        if (customer && this.hasFreshHostedLink(organizationId)) {
          check(event?.value === this.billable(organizationId) && event.customer === customer, "metering", () => `expected ${this.billable(organizationId)} for ${organizationId}, got ${JSON.stringify(event)}`);
          if (this.billable(organizationId) > 0) this.labels.add("metered");
        } else {
          check(event === undefined, "metering-only-subscribed", () => `unexpected meter event ${JSON.stringify(event)}`);
        }
      }
    }

    for (const organizationId of this.organizationIds()) {
      if (this.billable(organizationId) > 0 && !this.liveInD1(organizationId)) {
        check(this.deviceLimitNoticed(organizationId), "device-limit-notice", () => `${organizationId} has ${this.billable(organizationId)} billable devices and no notice this month`);
        this.labels.add(noticedBefore.has(organizationId) ? "device-limit-notice-repeat" : "device-limit-notice");
      }
    }
    for (const row of after) {
      if (row.status !== "active" || row.apns_expires_at === null) continue;
      const remaining = row.apns_expires_at - this.now;
      const needed = remaining <= 7 * DAY ? 2 : remaining <= 30 * DAY ? 1 : 0;
      if (needed === 0) continue;
      const perRecipient = new Map<string, number>();
      for (const mail of this.mail) {
        if (this.isApnsNotice(mail, row.id, row.apns_expires_at)) perRecipient.set(mail.to, (perRecipient.get(mail.to) ?? 0) + 1);
      }
      const most = Math.max(0, ...perRecipient.values());
      check(most >= needed, "apns-expiry-notice", () => `${row.id} expires ${date(row.apns_expires_at ?? 0)}: ${most} notices, needs ${needed}`);
      this.labels.add("apns-notice");
    }
  }

  private deviceLimitNoticed(organizationId: string) {
    return this.mail.some(
      (mail) => mail.text.includes(`/services/o/${organizationId}/billing`) && mail.subject.includes("free Mattrax Cloud device limit") && month(mail.at) === month(this.now),
    );
  }

  private isApnsNotice(mail: SentMail, linkId: string, expiresAt: number) {
    return mail.subject.startsWith("Apple push certificate") && mail.subject.endsWith(`expires ${date(expiresAt)}`) && mail.text.includes(`/servers/${linkId}`);
  }

  private organizationIds() {
    return [...new Set([this.organizations.acme, ...Object.values(this.organizations.personal)])];
  }

  private liveStripeSubscriptions(organizationId: string) {
    const customers = new Set(this.subscriptionRows(organizationId).map((row) => row.stripeCustomerId).filter((id): id is string => id !== null));
    return [...customers].flatMap((customer) => this.stripe.liveSubscriptionsOf(customer));
  }

  /** Properties that hold after every step, whatever happened before. */
  checkInvariants() {
    check(this.stripe.unknownRequests.length === 0, "stripe-requests-known", () => this.stripe.unknownRequests.join(", "));
    const rows = this.linkRows();
    for (const id of this.revoked) {
      check(rows.find((row) => row.id === id)?.status === "revoked", "revoked-is-final", () => `${id} is active again`);
    }
    for (const row of rows) if (row.status === "revoked") this.revoked.add(row.id);
    const approvals = this.db.prepare("SELECT id, link_id, key_sha256, organization_id FROM link_approvals WHERE link_id IS NOT NULL").all() as {
      id: string;
      link_id: string;
      key_sha256: string;
      organization_id: string;
    }[];
    const seen = new Set<string>();
    for (const approval of approvals) {
      check(!seen.has(approval.link_id), "one-link-per-approval", () => `${approval.link_id} came from two approvals`);
      seen.add(approval.link_id);
      const link = this.links.find((candidate) => candidate.id === approval.link_id);
      check(link?.key.sha256 === approval.key_sha256 && link.organizationId === approval.organization_id, "link-matches-approval", () => JSON.stringify(approval));
    }
    check(rows.length === this.links.length, "links-come-from-completions", () => `D1 has ${rows.length} links, completions made ${this.links.length}`);
    const notices = new Map<string, number>();
    for (const mail of this.mail) {
      if (!mail.subject.includes("free Mattrax Cloud device limit")) continue;
      const key = `${mail.to}|${month(mail.at)}|${/\/services\/o\/([^/]+)\/billing/.exec(mail.text)?.[1] ?? ""}`;
      notices.set(key, (notices.get(key) ?? 0) + 1);
    }
    for (const [key, count] of notices) check(count <= 1, "device-limit-notice-monthly", () => `${key} got ${count} notices`);
    const apns = new Map<string, number>();
    for (const mail of this.mail) {
      if (!mail.subject.startsWith("Apple push certificate")) continue;
      const key = `${mail.to}|${mail.subject}|${/\/servers\/(tl_[A-Za-z0-9_-]+)/.exec(mail.text)?.[1] ?? ""}`;
      apns.set(key, (apns.get(key) ?? 0) + 1);
    }
    for (const [key, count] of apns) check(count <= 2, "apns-notice-at-most-twice", () => `${key} got ${count} notices`);
  }

  snapshot() {
    return {
      now: this.now,
      links: this.linkRows().map((row) => ({ ...row, id: row.id })),
      subscriptions: this.subscriptionRows().map((row) => ({ status: row.status, linked: row.stripeSubscriptionId !== null })),
      stripe: [...this.stripe.subscriptions.values()].map((subscription) => ({
        status: subscription.status,
        selfHosted: this.stripe.selfHostedQuantity(subscription),
      })),
      queuedWebhooks: this.stripe.events.length,
      mail: this.mail.length,
    };
  }
}
