import type { DatabaseSync } from "node:sqlite";
import { betterAuth } from "better-auth";
import type { BetterAuthPlugin } from "better-auth";
import { APIError, createAuthEndpoint, createAuthMiddleware, sessionMiddleware } from "better-auth/api";
import { parseSessionOutput } from "better-auth/db";
import { bearer, deviceAuthorization, emailOTP, jwt, signJWT } from "better-auth/plugins";
import type { JwtOptions } from "better-auth/plugins";
import { passkey } from "@better-auth/passkey";
import { oauthProvider } from "@better-auth/oauth-provider";
import { Effect, Schema } from "effect";
import { Connections } from "../tenancy/connections";
import { isKeyId } from "../trust/signing";
import { mattraxServerDiscovery } from "../trust/sso";
import { recordRoute } from "../tenancy/tenants";
import { sendSignInCode } from "./identity";
import type { AppServices } from "../tenancy/runtime";
import { DEVICE_PAGE_PATH } from "../base/paths";
import { MTTX_CLIENT_ID } from "../trust/tokens";

const SignedTokenBody = Schema.Struct({
  claims: Schema.Record(Schema.String, Schema.Union([Schema.String, Schema.Number, Schema.Boolean, Schema.Array(Schema.String), Schema.Record(Schema.String, Schema.String)])),
  typ: Schema.optional(Schema.String),
});

const mattraxTokens = (options: JwtOptions) =>
  ({
    id: "mattrax-tokens",
    endpoints: {
      signMattraxToken: createAuthEndpoint.serverOnly({ method: "POST", body: Schema.toStandardSchemaV1(SignedTokenBody) }, async (ctx) => {
        const { claims, typ } = ctx.body;
        const token = await signJWT(ctx, { options, payload: claims, ...(typ === undefined ? null : { header: { typ } }) });
        return ctx.json({ token });
      }),
    },
  }) satisfies BetterAuthPlugin;

const accountSessions = () =>
  ({
    id: "mattrax-account-sessions",
    endpoints: {
      listSessions: createAuthEndpoint(
        "/list-sessions",
        {
          method: "GET",
          use: [sessionMiddleware],
          requireHeaders: true,
        },
        async (ctx) => {
          const activeSessions = (await ctx.context.internalAdapter.listSessions(ctx.context.session.user.id, { onlyActiveSessions: true })).filter(
            (session) => session.expiresAt > new Date(),
          );
          return ctx.json(activeSessions.map((session) => parseSessionOutput(ctx.context.options, session)));
        },
      ),
    },
  }) satisfies BetterAuthPlugin;

export type RunServices = <A, E>(effect: Effect.Effect<A, E, AppServices>) => Promise<A>;

export interface AuthDeps {
  readonly db: D1Database | DatabaseSync;
  readonly publicUrl: string;
  readonly secret: string;
  readonly run: RunServices;
  readonly rateLimit: (key: string, strict: boolean) => Promise<boolean>;
  readonly waitUntil: (promise: Promise<unknown>) => void;
  readonly quiet?: boolean;
}

export function createAuth(deps: AuthDeps) {
  const origin = new URL(deps.publicUrl);
  const jwtOptions: JwtOptions = { jwks: { keyPairConfig: { alg: "ES256" } }, jwt: { issuer: origin.origin } };
  return betterAuth({
    baseURL: deps.publicUrl,
    basePath: "/services/auth",
    secret: deps.secret,
    database: deps.db,
    trustedOrigins: [deps.publicUrl],
    logger: { disabled: deps.quiet ?? false },
    advanced: {
      ipAddress: { ipAddressHeaders: ["cf-connecting-ip"] },
      backgroundTasks: { handler: deps.waitUntil },
      cookiePrefix: "mattrax-services",
      useSecureCookies: origin.protocol === "https:",
    },
    rateLimit: {
      enabled: true,
      window: 60,
      max: 100,
      customStorage: {
        consume: async (key: string, rule: { max: number }) => ({
          allowed: await deps.rateLimit(key, rule.max <= 5),
          retryAfter: 60,
        }),
      },
    },
    hooks: {
      before: createAuthMiddleware(async (ctx) => {
        if (ctx.path !== "/email-otp/send-verification-otp") return;
        const body: unknown = ctx.body;
        const email =
          typeof body === "object" && body !== null && "email" in body && typeof body.email === "string" ? body.email.toLowerCase() : null;
        if (!email) return;
        if (!(await deps.rateLimit(`otp-email:${email}`, true))) {
          throw new APIError("TOO_MANY_REQUESTS", { message: "Too many sign-in codes for this address. Try again in a minute." });
        }
      }),
    },
    plugins: [
      emailOTP({
        otpLength: 8,
        expiresIn: 5 * 60,
        allowedAttempts: 3,
        sendVerificationOTP: async ({ email, otp, type }) => {
          if (type !== "sign-in") return;
          await deps.run(sendSignInCode(email, otp));
        },
      }),
      passkey({ rpID: origin.hostname, rpName: "Mattrax", origin: deps.publicUrl }),
      jwt(jwtOptions),
      mattraxTokens(jwtOptions),
      accountSessions(),
      bearer(),
      deviceAuthorization({
        verificationUri: DEVICE_PAGE_PATH,
        validateClient: (clientId) => clientId === MTTX_CLIENT_ID,
      }),
      oauthProvider({
        loginPage: "/services/login",
        consentPage: "/services/consent",
        scopes: ["openid", "email", "profile", "offline_access"],
        refreshTokenReuseInterval: 30,
        rateLimit: { token: false, userinfo: false },
        allowInsecureRedirectUri: (url) => url.hostname === "localhost" || url.hostname === "127.0.0.1" || url.hostname === "[::1]",
        extensions: [
          {
            clientDiscovery: mattraxServerDiscovery({
              secret: deps.secret,
              originOf: (keyId) => deps.run(Effect.gen(function* () {
                  const connections = yield* Connections;
                  return yield* connections.origin(keyId);
                })),
            }),
            claims: {
              idToken: async (input) => {
                if (input.user && isKeyId(input.client.clientId)) await deps.run(recordRoute(input.user.id, input.client.clientId));
                return {
                  email: input.user?.email,
                  email_verified: input.user?.emailVerified ?? false,
                  name: input.user?.name,
                };
              },
              userInfo: (input) => ({
                email: input.user.email,
                email_verified: input.user.emailVerified,
                name: input.user.name,
              }),
            },
          },
        ],
      }),
    ],
  });
}

export type Auth = ReturnType<typeof createAuth>;

