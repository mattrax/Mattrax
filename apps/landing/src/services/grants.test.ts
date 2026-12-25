import { Effect, Layer } from "effect";
import type { Clock } from "effect";
import { describe, expect, it } from "vite-plus/test";
import { createServicesApp } from "./app";
import { DAY } from "./common";
import { BurstLimit } from "./platform";
import { Connections } from "./connections";
import type { RequestOutcome } from "./connections";
import type { CloudRequest } from "./protocol";
import { migratedDatabase, testServices } from "./test-d1";
import { TENANT_GRANT_TYP } from "./tokens";

const BASE = "https://mattrax.app";
const SERVER = "https://pki.example.com";
const TENANT = "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV";
const OTHER_TENANT = "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAW";
const SELF_HOSTED_KEY = `sha256:${"1".repeat(64)}`;
const SQUATTER_KEY = `sha256:${"2".repeat(64)}`;
const HOSTED_KEY = `sha256:${"3".repeat(64)}`;
const OTHER_KEY = `sha256:${"4".repeat(64)}`;
const SILENT_KEY = `sha256:${"5".repeat(64)}`;
const CLOUD = "https://manage.mattrax.app";

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
type JsonObject = { [key: string]: Json };

type Answer = (keyId: string, request: CloudRequest) => RequestOutcome | Promise<RequestOutcome>;

const build = (options: { readonly grantsPerAccount?: number; readonly answer?: Answer } = {}) => {
  const db = migratedDatabase();
  const used = new Map<string, number>();
  const limit = options.grantsPerAccount ?? Number.POSITIVE_INFINITY;
  const asked: { keyId: string; request: CloudRequest }[] = [];
  let offset = 0;
  const seconds = () => Math.floor(Date.now() / 1000) + offset;
  const clock: Clock.Clock = {
    currentTimeMillisUnsafe: () => seconds() * 1000,
    currentTimeMillis: Effect.sync(() => seconds() * 1000),
    currentTimeNanosUnsafe: () => BigInt(seconds()) * 1_000_000_000n,
    currentTimeNanos: Effect.sync(() => BigInt(seconds()) * 1_000_000_000n),
    monotonicTimeNanosUnsafe: () => BigInt(seconds()) * 1_000_000_000n,
    monotonicTimeNanos: Effect.sync(() => BigInt(seconds()) * 1_000_000_000n),
    sleep: () => Effect.void,
  };
  const burst = Layer.succeed(BurstLimit, {
    allow: (key: string) =>
      Effect.sync(() => {
        const count = (used.get(key) ?? 0) + 1;
        used.set(key, count);
        return count <= limit;
      }),
  });
  const answer = options.answer ?? (() => ({ error: { code: "not_connected", message: "The server is not connected." } }));
  const connections = Connections.layer((keyId) => ({
    request: async (request) => {
      asked.push({ keyId, request });
      return answer(keyId, request);
    },
  }));
  const app = createServicesApp({
    infrastructure: Layer.mergeAll(testServices(db, { hostedServerKeys: [HOSTED_KEY], connections }), burst),
    authDatabase: db,
    publicUrl: BASE,
    secret: "0123456789abcdef0123456789abcdef0123",
    rateLimit: async () => true,
    waitUntil: () => {},
    clock,
  });
  const signIn = async (input: { readonly email: string; readonly emailVerified: boolean }) => {
    const context = await app.auth.$context;
    const user = await context.internalAdapter.createUser({ email: input.email, name: "Ada Lovelace", emailVerified: input.emailVerified }, { method: "email-otp" });
    const session = await context.internalAdapter.createSession(user.id);
    return { userId: user.id, token: session.token };
  };
  const server = (keyId: string, origin: string | null, lastSeen = seconds()) =>
    db.prepare("INSERT INTO servers (key_id, public_key, origin, last_seen_at) VALUES (?1, 'public', ?2, ?3)").run(keyId, origin, lastSeen);
  const route = (userId: string, keyId: string, origin: string) =>
    db.prepare("INSERT INTO account_servers (account_id, server_key, origin, signed_in_at) VALUES (?1, ?2, ?3, 0)").run(userId, keyId, origin);
  const routes = (userId: string) =>
    db.prepare("SELECT server_key FROM account_servers WHERE account_id = ?1 ORDER BY server_key").all(userId).map((row) => row.server_key);
  const forward = async (keyId: string, idToken: string) =>
    (await app.server.handle(keyId, "signed_in", { id_token: idToken }, { reserveApns: async () => true, ip: null })).reply;
  return { db, app, asked, signIn, server, route, routes, forward, advance: (by: number) => (offset += by) };
};

const post = (path: string, body: unknown, headers: Record<string, string> = {}) =>
  new Request(`${BASE}${path}`, { method: "POST", headers: { "content-type": "application/json", ...headers }, body: JSON.stringify(body) });

const json = async (response: Response) => ({ status: response.status, body: await response.json<JsonObject>() });

const decodePart = (part: string): JsonObject => JSON.parse(Buffer.from(part, "base64url").toString("utf8")) as JsonObject;

const verify = async (handle: (request: Request) => Promise<Response>, token: string) => {
  const [header, payload, signature] = token.split(".");
  const protectedHeader = decodePart(header);
  const jwks = await (await handle(new Request(`${BASE}/services/auth/jwks`))).json<{ keys: (JsonWebKey & { kid: string })[] }>();
  const jwk = jwks.keys.find((key) => key.kid === protectedHeader.kid);
  if (!jwk) return { valid: false, header: protectedHeader, claims: decodePart(payload) };
  const key = await crypto.subtle.importKey("jwk", jwk, { name: "ECDSA", namedCurve: "P-256" }, false, ["verify"]);
  const valid = await crypto.subtle.verify(
    { name: "ECDSA", hash: "SHA-256" },
    key,
    Buffer.from(signature, "base64url"),
    new TextEncoder().encode(`${header}.${payload}`),
  );
  return { valid, header: protectedHeader, claims: decodePart(payload) };
};

const bearer = (token: string) => ({ authorization: `Bearer ${token}` });

describe("account token routes", () => {
  it("refuse callers without an account session", async () => {
    const { app } = build();
    for (const [path, body] of [
      ["/services/api/id-token", { audience: SERVER }],
      ["/services/api/tenant-grants", { server_key: SELF_HOSTED_KEY, tenant_id: TENANT }],
    ] as const) {
      const response = await json(await app.handle(post(path, body)));
      expect(response.status).toBe(401);
      expect(response.body).toMatchObject({ _tag: "Unauthorized", code: "unauthorized" });
      const forged = await json(await app.handle(post(path, body, bearer("not-a-session"))));
      expect(forged.status).toBe(401);
    }
  });

  it("refuse cookie-style requests from another origin", async () => {
    const { app, signIn } = build();
    const { token } = await signIn({ email: "ada@example.com", emailVerified: true });
    const response = await json(await app.handle(post("/services/api/id-token", { audience: SERVER }, { ...bearer(token), origin: "https://evil.example.com" })));
    expect(response.status).toBe(401);
    expect(response.body).toMatchObject({ code: "cross_origin" });
  });

  it("issues an ID token for a server with the Mattrax SSO keys, issuer and claims", async () => {
    const { app, signIn } = build();
    const { userId, token } = await signIn({ email: "ada@example.com", emailVerified: true });

    const response = await json(await app.handle(post("/services/api/id-token", { audience: `${SERVER}/` }, bearer(token))));
    expect(response.status).toBe(200);
    const idToken = response.body.id_token as string;
    const { valid, header, claims } = await verify(app.handle, idToken);
    expect(valid).toBe(true);
    expect(header.alg).toBe("ES256");
    expect(header.typ).not.toBe(TENANT_GRANT_TYP);
    expect(claims).toMatchObject({
      iss: BASE,
      aud: SERVER,
      sub: userId,
      email: "ada@example.com",
      email_verified: true,
      name: "Ada Lovelace",
    });
    expect(claims.nonce).toBeUndefined();
    expect((claims.exp as number) - (claims.iat as number)).toBe(300);
    expect(response.body.expires_at).toBe(claims.exp);
  });

  it("refuses an audience that is not a server origin", async () => {
    const { app, signIn } = build();
    const { token } = await signIn({ email: "ada@example.com", emailVerified: true });
    for (const audience of ["http://pki.example.com", "https://pki.example.com/path", "mttx"]) {
      const response = await json(await app.handle(post("/services/api/id-token", { audience }, bearer(token))));
      expect(response.status).toBe(400);
    }
  });

  it("issues any verified account a tenant grant bound to the server key, that key's last announced origin and the tenant", async () => {
    const { app, signIn, server } = build();
    const { userId, token } = await signIn({ email: "ada@example.com", emailVerified: true });
    server(SELF_HOSTED_KEY, SERVER);
    const response = await json(await app.handle(post("/services/api/tenant-grants", { server_key: SELF_HOSTED_KEY, tenant_id: TENANT.toLowerCase() }, bearer(token))));
    expect(response.status).toBe(200);
    expect(response.body.origin).toBe(SERVER);
    const { valid, header, claims } = await verify(app.handle, response.body.grant as string);
    expect(valid).toBe(true);
    expect(header).toMatchObject({ alg: "ES256", typ: TENANT_GRANT_TYP });
    expect(claims).toMatchObject({ iss: BASE, aud: SERVER, server_key: SELF_HOSTED_KEY, tenant_id: TENANT, sub: userId, email: "ada@example.com", email_verified: true });
    expect((claims.exp as number) - (claims.iat as number)).toBe(600);
    expect(response.body.expires_at).toBe(claims.exp);
  });

  it("refuses a key that never announced an origin, and binds each grant to the key it names even when two keys share an origin", async () => {
    const { app, signIn, server } = build();
    const { token } = await signIn({ email: "ada@example.com", emailVerified: true });
    const grant = (key: string) => app.handle(post("/services/api/tenant-grants", { server_key: key, tenant_id: TENANT }, bearer(token)));
    expect((await grant(SELF_HOSTED_KEY)).status).toBe(404);
    server(SELF_HOSTED_KEY, null);
    expect((await grant(SELF_HOSTED_KEY)).status).toBe(404);
    server(SQUATTER_KEY, SERVER);
    server(HOSTED_KEY, CLOUD);
    for (const [key, origin] of [[SQUATTER_KEY, SERVER], [HOSTED_KEY, CLOUD]] as const) {
      const response = await json(await grant(key));
      expect(response.status).toBe(200);
      expect((await verify(app.handle, response.body.grant as string)).claims).toMatchObject({ aud: origin, server_key: key });
    }
  });

  it("refuses a tenant grant without a verified email, a valid server key or a valid tenant", async () => {
    const { app, signIn } = build();
    const unverified = await signIn({ email: "new@example.com", emailVerified: false });
    const refused = await json(await app.handle(post("/services/api/tenant-grants", { server_key: HOSTED_KEY, tenant_id: TENANT }, bearer(unverified.token))));
    expect(refused.status).toBe(403);
    expect(refused.body).toMatchObject({ code: "email_unverified" });

    const { token } = await signIn({ email: "ada@example.com", emailVerified: true });
    for (const body of [
      { server_key: SERVER, tenant_id: TENANT },
      { server_key: HOSTED_KEY, tenant_id: "contoso" },
      { server_key: HOSTED_KEY, tenant_id: "tnt_81ARZ3NDEKTSV4RRFFQ69G5FAV" },
      { server_key: HOSTED_KEY },
      { server: SERVER, tenant_id: TENANT },
    ]) {
      const response = await json(await app.handle(post("/services/api/tenant-grants", body, bearer(token))));
      expect(response.status).toBe(400);
    }
  });

  it("rate limits tenant grants per account", async () => {
    const { app, signIn, server } = build({ grantsPerAccount: 2 });
    server(HOSTED_KEY, CLOUD);
    const first = await signIn({ email: "ada@example.com", emailVerified: true });
    const second = await signIn({ email: "grace@example.com", emailVerified: true });
    const request = (token: string) => app.handle(post("/services/api/tenant-grants", { server_key: HOSTED_KEY, tenant_id: TENANT }, bearer(token)));
    expect((await request(first.token)).status).toBe(200);
    expect((await request(first.token)).status).toBe(200);
    expect((await request(first.token)).status).toBe(429);
    expect((await request(second.token)).status).toBe(200);
  });
});

const idTokenFor = async (app: ReturnType<typeof build>["app"], token: string, audience: string) =>
  (await json(await app.handle(post("/services/api/id-token", { audience }, bearer(token))))).body.id_token as string;

const forgedToken = async (claims: JsonObject, kid: string) => {
  const pair = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, false, ["sign", "verify"]);
  const part = (value: object) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const signed = `${part({ alg: "ES256", kid })}.${part(claims)}`;
  const signature = await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, pair.privateKey, new TextEncoder().encode(signed));
  return `${signed}.${Buffer.from(signature).toString("base64url")}`;
};

describe("signed_in", () => {
  it("routes an account to a server only for Cloud's own fresh ID token whose audience is the origin that key announced", async () => {
    const { app, signIn, server, routes, forward, advance } = build();
    const { userId, token } = await signIn({ email: "ada@example.com", emailVerified: true });
    server(SELF_HOSTED_KEY, SERVER);
    server(SQUATTER_KEY, null);
    const fresh = await idTokenFor(app, token, SERVER);
    const elsewhere = await idTokenFor(app, token, CLOUD);
    const header = decodePart(fresh.split(".")[0] ?? "");
    const forged = await forgedToken(decodePart(fresh.split(".")[1] ?? ""), String(header.kid));

    expect(await forward(SELF_HOSTED_KEY, forged)).toMatchObject({ error: { code: "invalid_token" } });
    expect(await forward(SELF_HOSTED_KEY, elsewhere)).toMatchObject({ error: { code: "invalid_token" } });
    expect(await forward(SQUATTER_KEY, fresh)).toMatchObject({ error: { code: "invalid_token" } });
    expect(routes(userId)).toEqual([]);

    expect(await forward(SELF_HOSTED_KEY, fresh)).toEqual({ ok: {} });
    expect(routes(userId)).toEqual([SELF_HOSTED_KEY]);

    const later = await idTokenFor(app, token, SERVER);
    advance(601);
    server(OTHER_KEY, SERVER);
    expect(await forward(OTHER_KEY, later)).toMatchObject({ error: { code: "invalid_token" } });
    expect(routes(userId)).toEqual([SELF_HOSTED_KEY]);
  });

  it("forgets a route at the daily cron once its last accepted sign-in is more than 90 days old", async () => {
    const { app, signIn, server, routes, forward, advance } = build();
    const { userId, token } = await signIn({ email: "ada@example.com", emailVerified: true });
    const session = async () => (await (await app.auth.$context).internalAdapter.createSession(userId)).token;
    server(SELF_HOSTED_KEY, SERVER);
    expect(await forward(SELF_HOSTED_KEY, await idTokenFor(app, token, SERVER))).toEqual({ ok: {} });
    advance(60 * DAY);
    expect(await forward(SELF_HOSTED_KEY, await idTokenFor(app, await session(), SERVER))).toEqual({ ok: {} });
    advance(89 * DAY);
    await app.dailyCron();
    expect(routes(userId)).toEqual([SELF_HOSTED_KEY]);
    advance(2 * DAY);
    await app.dailyCron();
    expect(routes(userId)).toEqual([]);
  });
});

describe("my tenants", () => {
  const ACCESS = { account: { sub: "", email: "ada@example.com", email_verified: true, name: "Ada Lovelace" } };
  const tenant = (tenant_id: string, name: string, permissions: string[]) => ({ tenant_id, name, permissions });

  it("asks every routed, connected server live, lists offline ones without tenants, and forgets a route only when its server answers with none", async () => {
    const answers: Record<string, RequestOutcome> = {
      [SELF_HOSTED_KEY]: { ok: { tenants: [tenant(TENANT, "Contoso", ["tenants:write"])] } },
      [HOSTED_KEY]: { ok: { tenants: [tenant(OTHER_TENANT, "Fabrikam", ["billing:manage"]), tenant(TENANT, "Acme", ["devices:self-enroll"])] } },
      [SQUATTER_KEY]: { ok: { tenants: [] } },
      [OTHER_KEY]: { error: { code: "timeout", message: "The server did not answer in time." } },
    };
    const { app, db, asked, signIn, server, route, routes } = build({ answer: (keyId) => answers[keyId] ?? { error: { code: "not_connected", message: "no" } } });
    const { userId, token } = await signIn({ email: "ada@example.com", emailVerified: true });
    const stranger = await signIn({ email: "grace@example.com", emailVerified: true });
    for (const key of [SELF_HOSTED_KEY, HOSTED_KEY, SQUATTER_KEY, OTHER_KEY]) server(key, key === HOSTED_KEY ? CLOUD : SERVER);
    server(SILENT_KEY, "https://silent.example.com", 0);
    for (const key of [SELF_HOSTED_KEY, HOSTED_KEY, SQUATTER_KEY, OTHER_KEY, SILENT_KEY]) route(userId, key, key === HOSTED_KEY ? CLOUD : key === SILENT_KEY ? "https://silent.example.com" : SERVER);
    route(stranger.userId, SELF_HOSTED_KEY, SERVER);
    db.prepare("INSERT INTO tenant_billing (server_key, tenant_id, stripe_customer_id, subscription_status, updated_at) VALUES (?1, ?2, 'cus_1', 'active', 0)").run(HOSTED_KEY, OTHER_TENANT);

    const response = await json(await app.handle(new Request(`${BASE}/services/api/me/tenants`, { headers: bearer(token) })));
    expect(response.status).toBe(200);
    expect(response.body).toEqual([
      { server_key: HOSTED_KEY, origin: CLOUD, connected: true, hosted: true, tenants: [{ ...tenant(TENANT, "Acme", ["devices:self-enroll"]), subscription: null }, { ...tenant(OTHER_TENANT, "Fabrikam", ["billing:manage"]), subscription: "active" }] },
      { server_key: SELF_HOSTED_KEY, origin: SERVER, connected: true, hosted: false, tenants: [{ ...tenant(TENANT, "Contoso", ["tenants:write"]), subscription: null }] },
      { server_key: OTHER_KEY, origin: SERVER, connected: false, hosted: false, tenants: [] },
      { server_key: SILENT_KEY, origin: "https://silent.example.com", connected: false, hosted: false, tenants: [] },
    ]);
    expect(asked.map((entry) => entry.keyId).sort()).toEqual([SELF_HOSTED_KEY, HOSTED_KEY, SQUATTER_KEY, OTHER_KEY].sort());
    expect(asked.every((entry) => JSON.stringify(entry.request) === JSON.stringify({ type: "access", body: { account: { ...ACCESS.account, sub: userId } } }))).toBe(true);
    expect(routes(userId)).toEqual([SELF_HOSTED_KEY, HOSTED_KEY, OTHER_KEY, SILENT_KEY].sort());
    expect(routes(stranger.userId)).toEqual([SELF_HOSTED_KEY]);
  });

  it("shows a fresh sign-in's server end to end", async () => {
    const { app, signIn, server, forward } = build({ answer: () => ({ ok: { tenants: [tenant(TENANT, "Contoso", ["tenants:write"])] } }) });
    const { token } = await signIn({ email: "ada@example.com", emailVerified: true });
    server(SELF_HOSTED_KEY, SERVER);
    expect(await forward(SELF_HOSTED_KEY, await idTokenFor(app, token, SERVER))).toEqual({ ok: {} });
    const response = await json(await app.handle(new Request(`${BASE}/services/api/me/tenants`, { headers: bearer(token) })));
    expect(response.body).toEqual([{ server_key: SELF_HOSTED_KEY, origin: SERVER, connected: true, hosted: false, tenants: [{ ...tenant(TENANT, "Contoso", ["tenants:write"]), subscription: null }] }]);
  });
});

describe("CLI device sign-in", () => {
  it("gives mttx a bearer session once a signed-in account approves the code", async () => {
    const { app, signIn } = build();
    const { userId, token } = await signIn({ email: "ada@example.com", emailVerified: true });

    const refused = await app.handle(post("/services/auth/device/code", { client_id: "other" }));
    expect(refused.status).toBe(400);

    const code = await json(await app.handle(post("/services/auth/device/code", { client_id: "mttx" })));
    expect(code.status).toBe(200);
    expect(code.body.verification_uri).toBe(`${BASE}/services/device`);
    const userCode = code.body.user_code as string;
    const deviceCode = code.body.device_code as string;
    const poll = () =>
      app.handle(post("/services/auth/device/token", { grant_type: "urn:ietf:params:oauth:grant-type:device_code", device_code: deviceCode, client_id: "mttx" }));

    const claimed = await json(await app.handle(new Request(`${BASE}/services/auth/device?user_code=${userCode}`, { headers: bearer(token) })));
    expect(claimed.body).toMatchObject({ status: "pending", client_id: "mttx" });
    const approved = await app.handle(post("/services/auth/device/approve", { userCode }, { ...bearer(token), origin: BASE }));
    expect(approved.status).toBe(200);

    const issued = await json(await poll());
    expect(issued.status).toBe(200);
    expect(issued.body.token_type).toBe("Bearer");
    const accessToken = issued.body.access_token as string;

    const idToken = await json(await app.handle(post("/services/api/id-token", { audience: SERVER }, bearer(accessToken))));
    expect(idToken.status).toBe(200);
    expect((await verify(app.handle, idToken.body.id_token as string)).claims.sub).toBe(userId);
  });
});