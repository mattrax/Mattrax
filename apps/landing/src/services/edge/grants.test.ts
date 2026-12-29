import { Effect, Layer } from "effect";
import type { Clock } from "effect";
import { describe, expect, it } from "vite-plus/test";
import { createServicesApp } from "./app";
import { DAY } from "../platform/common";
import { BurstLimit } from "../platform/platform";
import { Connections } from "../tenancy/connections";
import type { RequestOutcome } from "../tenancy/connections";
import type { CloudRequest } from "../tenancy/protocol";
import { migratedDatabase, testServices } from "../testing/test-d1";
import { TENANT_GRANT_TYP } from "../trust/tokens";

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

const STARTED_AT_SECONDS = 1_767_225_600;

const build = (options: { readonly grantsPerAccount?: number; readonly answer?: Answer } = {}) => {
  const db = migratedDatabase();
  const used = new Map<string, number>();
  const limit = options.grantsPerAccount ?? Number.POSITIVE_INFINITY;
  const asked: { keyId: string; request: CloudRequest }[] = [];
  const origins = new Map<string, string | null>();
  let offset = 0;
  const seconds = () => STARTED_AT_SECONDS + offset;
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
    origin: async () => origins.get(keyId) ?? null,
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
  const server = (keyId: string, origin: string | null) => origins.set(keyId, origin);
  const announce = async (keyId: string, origin: string) => {
    origins.set(keyId, origin);
    return (await app.server.handle(keyId, "hello", { origin, version: "0.1.0" }, { reserveApns: async () => true, ip: null })).reply;
  };
  const routes = (userId: string) =>
    db.prepare("SELECT server_key FROM account_servers WHERE account_id = ?1 ORDER BY server_key").all(userId).map((row) => row.server_key);
  return { db, app, asked, signIn, server, announce, routes, now: seconds, advance: (by: number) => (offset += by) };
};

const ID_TOKEN_URL = `${BASE}/services/api/id-token`;

const dpopKey = async () => {
  const pair = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign", "verify"]);
  const { kty, crv, x, y } = await crypto.subtle.exportKey("jwk", pair.publicKey);
  const part = (value: object) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const thumbprint = Buffer.from(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(JSON.stringify({ crv, kty, x, y })))).toString("base64url");
  const proof = async (claims: { readonly htm?: string; readonly htu?: string; readonly iat: number }) => {
    const signed = `${part({ typ: "dpop+jwt", alg: "ES256", jwk: { kty, crv, x, y } })}.${part({ jti: crypto.randomUUID(), htm: "POST", htu: ID_TOKEN_URL, ...claims })}`;
    const signature = await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, pair.privateKey, new TextEncoder().encode(signed));
    return `${signed}.${Buffer.from(signature).toString("base64url")}`;
  };
  return { thumbprint, proof };
};

const bound = async (now: number, token: string) => ({ ...bearer(token), dpop: await (await dpopKey()).proof({ iat: now }) });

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
      ["/services/api/id-token", { audience: SELF_HOSTED_KEY }],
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
    const response = await json(await app.handle(post("/services/api/id-token", { audience: SELF_HOSTED_KEY }, { ...bearer(token), origin: "https://evil.example.com" })));
    expect(response.status).toBe(401);
    expect(response.body).toMatchObject({ code: "cross_origin" });
  });

  it("issues an ID token for a server key with the Mattrax SSO keys, issuer and claims, bound to the proof's key", async () => {
    const { app, signIn, now } = build();
    const { userId, token } = await signIn({ email: "ada@example.com", emailVerified: true });

    const key = await dpopKey();
    const response = await json(await app.handle(post("/services/api/id-token", { audience: SELF_HOSTED_KEY }, { ...bearer(token), dpop: await key.proof({ iat: now() }) })));
    expect(response.status).toBe(200);
    const idToken = response.body.id_token as string;
    const { valid, header, claims } = await verify(app.handle, idToken);
    expect(valid).toBe(true);
    expect(header.alg).toBe("ES256");
    expect(header.typ).not.toBe(TENANT_GRANT_TYP);
    expect(claims).toMatchObject({
      iss: BASE,
      aud: SELF_HOSTED_KEY,
      sub: userId,
      email: "ada@example.com",
      email_verified: true,
      name: "Ada Lovelace",
      cnf: { jkt: key.thumbprint },
    });
    expect(claims.nonce).toBeUndefined();
    expect((claims.exp as number) - (claims.iat as number)).toBe(300);
    expect(response.body.expires_at).toBe(claims.exp);
  });

  it("refuses an ID token without a fresh proof for this request", async () => {
    const { app, signIn, now } = build();
    const { token } = await signIn({ email: "ada@example.com", emailVerified: true });
    const key = await dpopKey();
    for (const dpop of [
      undefined,
      "not-a-proof",
      await key.proof({ iat: now(), htm: "GET" }),
      await key.proof({ iat: now(), htu: `${BASE}/services/api/tenant-grants` }),
      await key.proof({ iat: now() - 120 }),
    ]) {
      const headers = dpop === undefined ? bearer(token) : { ...bearer(token), dpop };
      const response = await json(await app.handle(post("/services/api/id-token", { audience: SELF_HOSTED_KEY }, headers)));
      expect(response.status).toBe(400);
    }
  });

  it("refuses an audience that is not a server key ID", async () => {
    const { app, signIn, now } = build();
    const { token } = await signIn({ email: "ada@example.com", emailVerified: true });
    for (const audience of [SERVER, `${SELF_HOSTED_KEY}0`, SELF_HOSTED_KEY.toUpperCase(), "mttx"]) {
      const response = await json(await app.handle(post("/services/api/id-token", { audience }, await bound(now(), token))));
      expect(response.status).toBe(400);
    }
  });

  it("issues any verified account a tenant grant whose audience is the server key, and hands back the origin its connection announced", async () => {
    const { app, signIn, server } = build();
    const { userId, token } = await signIn({ email: "ada@example.com", emailVerified: true });
    server(SELF_HOSTED_KEY, SERVER);
    const response = await json(await app.handle(post("/services/api/tenant-grants", { server_key: SELF_HOSTED_KEY, tenant_id: TENANT.toLowerCase() }, bearer(token))));
    expect(response.status).toBe(200);
    expect(response.body.origin).toBe(SERVER);
    const { valid, header, claims } = await verify(app.handle, response.body.grant as string);
    expect(valid).toBe(true);
    expect(header).toMatchObject({ alg: "ES256", typ: TENANT_GRANT_TYP });
    expect(claims.server_key).toBeUndefined();
    expect(claims).toMatchObject({ iss: BASE, aud: SELF_HOSTED_KEY, tenant_id: TENANT, sub: userId, email: "ada@example.com", email_verified: true });
    expect((claims.exp as number) - (claims.iat as number)).toBe(600);
    expect(response.body.expires_at).toBe(claims.exp);
  });

  it("refuses a key whose connection announced no origin, and binds each grant to the key it names even when two keys share an origin", async () => {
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
      expect(response.body.origin).toBe(origin);
      expect((await verify(app.handle, response.body.grant as string)).claims).toMatchObject({ aud: key });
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

const idTokenFor = async ({ app, now }: ReturnType<typeof build>, token: string, audience: string) =>
  (await json(await app.handle(post("/services/api/id-token", { audience }, await bound(now(), token))))).body.id_token as string;

const authorizeQuery = async (keyId: string, redirectUri: string) => {
  const verifier = crypto.randomUUID().repeat(2);
  const challenge = Buffer.from(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier))).toString("base64url");
  const query = new URLSearchParams({ response_type: "code", client_id: keyId, redirect_uri: redirectUri, scope: "openid email", state: "s", nonce: "n", code_challenge: challenge, code_challenge_method: "S256" });
  return { verifier, query };
};

const authorizationCode = async ({ app }: ReturnType<typeof build>, token: string, keyId: string, redirectUri: string) => {
  const { verifier, query } = await authorizeQuery(keyId, redirectUri);
  const authorized = await app.handle(new Request(`${BASE}/services/auth/oauth2/authorize?${query}`, { headers: bearer(token), redirect: "manual" }));
  const consentQuery = new URL(authorized.headers.get("location") ?? "", BASE).search.slice(1);
  const consented = await app.handle(post("/services/auth/oauth2/consent", { accept: true, oauth_query: consentQuery }, { ...bearer(token), origin: BASE }));
  expect(consented.status).toBe(200);
  return { verifier, code: new URL((await consented.json<{ url: string }>()).url).searchParams.get("code") ?? "" };
};

const redeem = (app: ReturnType<typeof build>["app"], keyId: string, secret: string, code: string, verifier: string, redirectUri: string) => {
  const form = new URLSearchParams({ grant_type: "authorization_code", code, redirect_uri: redirectUri, code_verifier: verifier });
  const basic = Buffer.from(`${encodeURIComponent(keyId)}:${encodeURIComponent(secret)}`).toString("base64");
  return app.handle(
    new Request(`${BASE}/services/auth/oauth2/token`, { method: "POST", headers: { "content-type": "application/x-www-form-urlencoded", authorization: `Basic ${basic}` }, body: form }),
  );
};

const helloSecret = async (built: ReturnType<typeof build>, keyId: string, origin: string) => {
  const reply = (await built.announce(keyId, origin)) as { ok: { client_secret: string } };
  return reply.ok.client_secret;
};

const browserSignIn = async (built: ReturnType<typeof build>, token: string, keyId: string, origin: string) => {
  const secret = await helloSecret(built, keyId, origin);
  const redirectUri = `${origin}/auth/sso/callback`;
  const { code, verifier } = await authorizationCode(built, token, keyId, redirectUri);
  const issued = await redeem(built.app, keyId, secret, code, verifier, redirectUri);
  expect(issued.status).toBe(200);
  return (await issued.json<{ id_token: string }>()).id_token;
};

describe("Mattrax SSO clients", () => {
  it("hands each key its own client secret in hello, the same on every connection", async () => {
    const built = build();
    const first = await helloSecret(built, SELF_HOSTED_KEY, SERVER);
    expect(first.length).toBeGreaterThanOrEqual(32);
    expect(await helloSecret(built, SELF_HOSTED_KEY, CLOUD)).toBe(first);
    expect(await helloSecret(built, SQUATTER_KEY, SERVER)).not.toBe(first);
  });

  it("redirects only to the origin the key's live connection announced", async () => {
    const built = build();
    const { app, signIn, server } = built;
    const { token } = await signIn({ email: "ada@example.com", emailVerified: true });
    const authorize = async (keyId: string, redirectUri: string) => {
      const { query } = await authorizeQuery(keyId, redirectUri);
      const response = await app.handle(new Request(`${BASE}/services/auth/oauth2/authorize?${query}`, { headers: bearer(token), redirect: "manual" }));
      return new URL(response.headers.get("location") ?? "", BASE);
    };
    server(SELF_HOSTED_KEY, SERVER);
    expect((await authorize(SELF_HOSTED_KEY, `${SERVER}/auth/sso/callback`)).pathname).toBe("/services/consent");
    expect((await authorize(SELF_HOSTED_KEY, `${CLOUD}/auth/sso/callback`)).pathname).not.toBe("/services/consent");
    server(SELF_HOSTED_KEY, null);
    expect((await authorize(SELF_HOSTED_KEY, `${SERVER}/auth/sso/callback`)).pathname).not.toBe("/services/consent");
  });

  it("redeems a code only for the key it was issued to, with that key's secret", async () => {
    const built = build();
    const { app, signIn } = built;
    const { token } = await signIn({ email: "ada@example.com", emailVerified: true });
    const secret = await helloSecret(built, SELF_HOSTED_KEY, SERVER);
    const squatterSecret = await helloSecret(built, SQUATTER_KEY, SERVER);
    const redirectUri = `${SERVER}/auth/sso/callback`;
    const { code, verifier } = await authorizationCode(built, token, SELF_HOSTED_KEY, redirectUri);
    expect((await redeem(app, SELF_HOSTED_KEY, squatterSecret, code, verifier, redirectUri)).status).toBe(401);
    expect((await redeem(app, SQUATTER_KEY, squatterSecret, code, verifier, redirectUri)).status).not.toBe(200);
    expect((await redeem(app, SELF_HOSTED_KEY, secret, code, verifier, redirectUri)).status).toBe(200);
  });
});

describe("routes", () => {
  it("records the server key when the browser flow issues an ID token to its client", async () => {
    const built = build();
    const { signIn, routes } = built;
    const ada = await signIn({ email: "ada@example.com", emailVerified: true });
    const grace = await signIn({ email: "grace@example.com", emailVerified: true });
    expect((await verify(built.app.handle, await browserSignIn(built, ada.token, SELF_HOSTED_KEY, SERVER))).claims).toMatchObject({ aud: SELF_HOSTED_KEY, sub: ada.userId });
    await browserSignIn(built, grace.token, SELF_HOSTED_KEY, SERVER);
    await browserSignIn(built, ada.token, HOSTED_KEY, CLOUD);
    expect(routes(ada.userId)).toEqual([SELF_HOSTED_KEY, HOSTED_KEY]);
    expect(routes(grace.userId)).toEqual([SELF_HOSTED_KEY]);
  });

  it("records the audience key each time Cloud issues an ID token, and forgets it at the daily cron 90 days after the last one", async () => {
    const built = build();
    const { app, signIn, routes, advance } = built;
    const { userId, token } = await signIn({ email: "ada@example.com", emailVerified: true });
    const session = async () => (await (await app.auth.$context).internalAdapter.createSession(userId)).token;
    expect(routes(userId)).toEqual([]);
    await idTokenFor(built, token, SELF_HOSTED_KEY);
    await idTokenFor(built, token, HOSTED_KEY);
    expect(routes(userId)).toEqual([SELF_HOSTED_KEY, HOSTED_KEY]);
    advance(60 * DAY);
    await idTokenFor(built, await session(), SELF_HOSTED_KEY);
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
  const EMPTY = "https://empty.example.com";
  const SLOW = "https://slow.example.com";

  it("asks each routed key over its own connection, never a key that only shares an origin, and forgets a route only when its server answers with no tenants", async () => {
    const EMPTY_KEY = `sha256:${"6".repeat(64)}`;
    const answers: Record<string, RequestOutcome> = {
      [SELF_HOSTED_KEY]: { ok: { tenants: [tenant(TENANT, "Contoso", ["tenants:write"])] } },
      [HOSTED_KEY]: { ok: { tenants: [tenant(OTHER_TENANT, "Fabrikam", ["billing:manage"]), tenant(TENANT, "Acme", ["devices:self-enroll"])] } },
      [EMPTY_KEY]: { ok: { tenants: [] } },
      [OTHER_KEY]: { error: { code: "timeout", message: "The server did not answer in time." } },
    };
    const built = build({ answer: (keyId) => answers[keyId] ?? { ok: { tenants: [tenant(TENANT, "Rogue", ["tenants:write"])] } } });
    const { app, asked, signIn, announce, routes } = built;
    const { userId, token } = await signIn({ email: "ada@example.com", emailVerified: true });
    const stranger = await signIn({ email: "grace@example.com", emailVerified: true });
    for (const key of [SELF_HOSTED_KEY, HOSTED_KEY, EMPTY_KEY, OTHER_KEY, SILENT_KEY]) await idTokenFor(built, token, key);
    await idTokenFor(built, stranger.token, SQUATTER_KEY);
    for (const [key, origin] of [
      [SELF_HOSTED_KEY, SERVER],
      [HOSTED_KEY, CLOUD],
      [EMPTY_KEY, EMPTY],
      [OTHER_KEY, SLOW],
      [SQUATTER_KEY, SERVER],
    ] as const) {
      expect(await announce(key, origin)).toMatchObject({ ok: {} });
    }

    const response = await json(await app.handle(new Request(`${BASE}/services/api/me/tenants`, { headers: bearer(token) })));
    expect(response.status).toBe(200);
    expect(response.body).toEqual([
      { status: "connected", server_key: SELF_HOSTED_KEY, origin: SERVER, hosted: false, tenants: [tenant(TENANT, "Contoso", ["tenants:write"])] },
      { status: "connected", server_key: HOSTED_KEY, origin: CLOUD, hosted: true, tenants: [tenant(TENANT, "Acme", ["devices:self-enroll"]), tenant(OTHER_TENANT, "Fabrikam", ["billing:manage"])] },
      { status: "offline", server_key: OTHER_KEY, origin: SLOW },
      { status: "offline", server_key: SILENT_KEY, origin: null },
    ]);
    expect(asked.map((entry) => entry.keyId).sort()).toEqual([SELF_HOSTED_KEY, HOSTED_KEY, EMPTY_KEY, OTHER_KEY].sort());
    expect(asked.every((entry) => JSON.stringify(entry.request) === JSON.stringify({ type: "access", body: { account: { ...ACCESS.account, sub: userId } } }))).toBe(true);
    expect(routes(userId)).toEqual([SELF_HOSTED_KEY, HOSTED_KEY, OTHER_KEY, SILENT_KEY]);
    expect(routes(stranger.userId)).toEqual([SQUATTER_KEY]);
  });
});

describe("CLI device sign-in", () => {
  it("gives mttx a bearer session once a signed-in account approves the code", async () => {
    const { app, signIn, now } = build();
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

    const idToken = await json(await app.handle(post("/services/api/id-token", { audience: SELF_HOSTED_KEY }, await bound(now(), accessToken))));
    expect(idToken.status).toBe(200);
    expect((await verify(app.handle, idToken.body.id_token as string)).claims.sub).toBe(userId);
  });
});
