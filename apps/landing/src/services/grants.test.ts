import { Effect, Layer } from "effect";
import { describe, expect, it } from "vite-plus/test";
import { createServicesApp } from "./app";
import { BurstLimit } from "./platform";
import { migratedDatabase, testServices } from "./test-d1";
import { TENANT_GRANT_TYP } from "./tokens";

const BASE = "https://mattrax.app";
const SERVER = "https://pki.example.com";
const TENANT = "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV";
const PUBLISHED = "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAW";
const SELF_HOSTED_KEY = `sha256:${"1".repeat(64)}`;
const SQUATTER_KEY = `sha256:${"2".repeat(64)}`;
const HOSTED_KEY = `sha256:${"3".repeat(64)}`;
const CLOUD = "https://manage.mattrax.app";

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
type JsonObject = { [key: string]: Json };

const build = (options: { readonly grantsPerAccount?: number } = {}) => {
  const db = migratedDatabase();
  const used = new Map<string, number>();
  const limit = options.grantsPerAccount ?? Number.POSITIVE_INFINITY;
  const burst = Layer.succeed(BurstLimit, {
    allow: (key: string) =>
      Effect.sync(() => {
        const count = (used.get(key) ?? 0) + 1;
        used.set(key, count);
        return count <= limit;
      }),
  });
  const app = createServicesApp({
    infrastructure: Layer.merge(testServices(db, { hostedServerKeys: [HOSTED_KEY] }), burst),
    authDatabase: db,
    publicUrl: BASE,
    secret: "0123456789abcdef0123456789abcdef0123",
    rateLimit: async () => true,
    waitUntil: () => {},
  });
  const signIn = async (input: { readonly email: string; readonly emailVerified: boolean }) => {
    const context = await app.auth.$context;
    const user = await context.internalAdapter.createUser({ email: input.email, name: "Ada Lovelace", emailVerified: input.emailVerified }, { method: "email-otp" });
    const session = await context.internalAdapter.createSession(user.id);
    return { userId: user.id, token: session.token };
  };
  const server = (keyId: string, origin: string, owner: string | null = null, confirmed = false) =>
    db
      .prepare("INSERT INTO servers (key_id, public_key, origin, last_seen_at, owner_user_id, origin_confirmed) VALUES (?1, 'public', ?2, 0, ?3, ?4)")
      .run(keyId, origin, owner, confirmed ? 1 : 0);
  const publish = (keyId: string, userId: string, permissions: readonly string[], deleted = false) => {
    db.prepare("INSERT INTO tenants (server_key, tenant_id, name, deleted, updated_at) VALUES (?1, ?2, 'Acme', ?3, 0)").run(keyId, PUBLISHED, deleted ? 1 : 0);
    db.prepare("INSERT INTO tenant_access (server_key, tenant_id, kind, value, permissions) VALUES (?1, ?2, 'subject', ?3, ?4)").run(
      keyId,
      PUBLISHED,
      userId,
      JSON.stringify(permissions),
    );
  };
  return { db, app, signIn, server, publish };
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

  it("issues a tenant grant bound to the server key, its last reported origin and the tenant to the account that claimed the server", async () => {
    const { app, signIn, server } = build();
    const { userId, token } = await signIn({ email: "ada@example.com", emailVerified: true });
    server(SELF_HOSTED_KEY, SERVER, userId);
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

  it("grants a self-hosted server's tenants only to its claimer or an account with tenants:write on a live tenant there, judged for the named key alone", async () => {
    const { app, signIn, server, publish } = build();
    const owner = await signIn({ email: "owner@example.com", emailVerified: true });
    const writer = await signIn({ email: "writer@example.com", emailVerified: true });
    const stranger = await signIn({ email: "stranger@example.com", emailVerified: true });
    const grant = (token: string, key = SELF_HOSTED_KEY) => app.handle(post("/services/api/tenant-grants", { server_key: key, tenant_id: TENANT }, bearer(token)));

    const unknown = await json(await grant(owner.token));
    expect(unknown.status).toBe(404);

    server(SELF_HOSTED_KEY, SERVER, owner.userId);
    publish(SELF_HOSTED_KEY, writer.userId, ["tenants:write"]);
    expect((await grant(owner.token)).status).toBe(200);
    expect((await grant(writer.token)).status).toBe(200);
    const refused = await json(await grant(stranger.token));
    expect(refused.status).toBe(403);
    expect(refused.body).toMatchObject({ code: "not_allowed" });
    expect(String(refused.body.message)).toContain("Claim the server");

    server(SQUATTER_KEY, SERVER, stranger.userId);
    const issued = async (token: string, key: string) => {
      const response = await json(await grant(token, key));
      return response.status === 200 ? (await verify(app.handle, response.body.grant as string)).claims : response.status;
    };
    expect(await issued(stranger.token, SQUATTER_KEY)).toMatchObject({ aud: SERVER, server_key: SQUATTER_KEY });
    expect(await issued(stranger.token, SELF_HOSTED_KEY)).toBe(403);
    expect(await issued(owner.token, SELF_HOSTED_KEY)).toMatchObject({ aud: SERVER, server_key: SELF_HOSTED_KEY });
    expect(await issued(owner.token, SQUATTER_KEY)).toBe(403);
    expect(await issued(writer.token, SQUATTER_KEY)).toBe(403);
  });

  it("does not count tenants:write on a deleted tenant", async () => {
    const { app, signIn, server, publish } = build();
    const writer = await signIn({ email: "writer@example.com", emailVerified: true });
    server(SELF_HOSTED_KEY, SERVER);
    publish(SELF_HOSTED_KEY, writer.userId, ["tenants:write"], true);
    expect((await app.handle(post("/services/api/tenant-grants", { server_key: SELF_HOSTED_KEY, tenant_id: TENANT }, bearer(writer.token)))).status).toBe(403);
  });

  it("grants a hosted server's tenants to any verified account", async () => {
    const { app, signIn, server } = build();
    server(HOSTED_KEY, CLOUD);
    const { token } = await signIn({ email: "ada@example.com", emailVerified: true });
    expect((await app.handle(post("/services/api/tenant-grants", { server_key: HOSTED_KEY, tenant_id: TENANT }, bearer(token)))).status).toBe(200);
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