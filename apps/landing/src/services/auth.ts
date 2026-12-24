import type { DatabaseSync } from "node:sqlite";
import { betterAuth } from "better-auth";
import type { BetterAuthPlugin } from "better-auth";
import { APIError, createAuthEndpoint, createAuthMiddleware } from "better-auth/api";
import { bearer, deviceAuthorization, emailOTP, jwt, organization, signJWT } from "better-auth/plugins";
import type { JwtOptions } from "better-auth/plugins";
import { passkey } from "@better-auth/passkey";
import { oauthProvider } from "@better-auth/oauth-provider";
import { stripe } from "@better-auth/stripe";
import type Stripe from "stripe";
import { Schema } from "effect";
import type { Effect } from "effect";
import { authorizeReference, onSubscriptionComplete, stripePlans } from "./billing";
import { mattraxServerDiscovery, orgsClaim } from "./sso";
import { stripePriceIds } from "./stripe";
import { assertOrganizationDeletable, notifyInvitation, sendSignInCode } from "./identity";
import type { AppServices } from "./runtime";
import { DEVICE_PAGE_PATH } from "./paths";
import { MTTX_CLIENT_ID } from "./tokens";

const SignedTokenBody = Schema.Struct({
  claims: Schema.Record(Schema.String, Schema.Union([Schema.String, Schema.Number, Schema.Boolean, Schema.Array(Schema.String)])),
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

export type RunServices = <A, E>(effect: Effect.Effect<A, E, AppServices>) => Promise<A>;

export interface AuthDeps {
  readonly db: D1Database | DatabaseSync;
  readonly publicUrl: string;
  readonly secret: string;
  readonly stripe: Stripe;
  readonly stripeWebhookSecret: string;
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
    databaseHooks: {
      user: {
        create: {
          after: async (user, ctx) => {
            if (!ctx) return;
            const adapter = ctx.context.adapter;
            const organization = await adapter.create<{ id: string }>({
              model: "organization",
              data: { name: user.name || "Personal", slug: `personal-${user.id}`, createdAt: new Date() },
            });
            await adapter.create({
              model: "member",
              data: { organizationId: organization.id, userId: user.id, role: "owner", createdAt: new Date() },
            });
          },
        },
      },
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
      organization({
        requireEmailVerificationOnInvitation: true,
        sendInvitationEmail: async (data) => {
          await deps.run(notifyInvitation(data));
        },
        organizationHooks: {
          beforeDeleteOrganization: async ({ organization }) => {
            const blocked = await deps.run(assertOrganizationDeletable(organization.id));
            if (blocked) throw new APIError("BAD_REQUEST", { message: blocked });
          },
        },
      }),
      jwt(jwtOptions),
      mattraxTokens(jwtOptions),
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
            clientDiscovery: mattraxServerDiscovery,
            claims: {
              idToken: (input) =>
                deps.run(orgsClaim(input.user, input.client.clientId)).then((orgs) => ({
                  email: input.user?.email,
                  email_verified: input.user?.emailVerified ?? false,
                  name: input.user?.name,
                  "https://mattrax.app/orgs": orgs,
                })),
              userInfo: (input) =>
                deps.run(orgsClaim(input.user, input.client?.clientId ?? "")).then((orgs) => ({
                  email: input.user.email,
                  email_verified: input.user.emailVerified,
                  name: input.user.name,
                  "https://mattrax.app/orgs": orgs,
                })),
            },
          },
        ],
      }),
      stripe({
        stripeClient: deps.stripe,
        stripeWebhookSecret: deps.stripeWebhookSecret,
        createCustomerOnSignUp: false,
        organization: { enabled: true },
        subscription: {
          enabled: true,
          plans: async () => stripePlans(await stripePriceIds(deps.stripe)),
          authorizeReference: async ({ user, referenceId, action }) =>
            action === "list-subscription" || (await deps.run(authorizeReference(user.id, referenceId, action))),
          onSubscriptionComplete: async ({ subscription }) => {
            await deps.run(onSubscriptionComplete(subscription.referenceId));
          },
          onSubscriptionUpdate: async ({ subscription }) => {
            await deps.run(onSubscriptionComplete(subscription.referenceId));
          },
        },
      }),
    ],
  });
}

export type Auth = ReturnType<typeof createAuth>;

