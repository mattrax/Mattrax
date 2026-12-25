import { bindings, defineConfig, exports, triggers } from "cf/config";
import * as entrypoint from "./src/entry.ts" with { type: "cf-worker" };

export default defineConfig((ctx) => ({
  accountId: "f8b7c4b3e3ed4fb3d04a4264e21dd18e",
  worker: {
    name: "mattrax",
    compatibilityDate: "2026-12-19",
    // webcrypto_modern_algorithms: ML-DSA-65 for the server connection handshake.
    compatibilityFlags: ["nodejs_compat", "webcrypto_modern_algorithms"],
    domains: ["mattrax.app"],
    workersDev: false,
    observability: {
      enabled: true,
      issues: { enabled: true },
      logs: {
        enabled: true,
        persist: false,
        destinations: ["axiom-mattrax-production-logs"],
      },
      traces: {
        enabled: true,
        persist: false,
        destinations: ["axiom-mattrax-production-traces"],
      },
    },
    // The site is prerendered into static assets. Cloudflare serves matching
    // pages and files from its edge cache; the Solid Start handler runs for the
    // PostHog reverse proxy, the hosted services under /services and any
    // requests that do not match an asset. src/entry.ts wraps it to add the
    // daily cron.
    entrypoint,
    // One ServerConnection per server key holds that server's WebSockets (/services/connect).
    exports: {
      ServerConnection: exports.durableObject({ storage: "sqlite" }),
    },
    assets: {
      // In development there are no prerendered HTML assets, so unmatched
      // requests must reach the Solid Start dev handler instead of 404.html.
      notFoundHandling: ctx.mode === "development" ? "none" : "404-page",
      runWorkerFirst: ["/ph_4DkU/*", "/services", "/services/*", "/.well-known/openid-configuration"],
    },
    // Vendor certificate renewal (see src/services/vendor.ts), subscription resync, enrollment limits and hosted usage.
    triggers: [triggers.scheduled({ schedule: "17 8 * * *" })],
    env: {
      // Hosted services (/services/api). Tables are created by the SQL files
      // in migrations/. The database's primary is in Eastern North America.
      DB: bindings.d1({ id: "989221c1-bf46-47f0-bf72-d05646773465", name: "mattrax" }),
      PUBLIC_URL: bindings.text(ctx.mode === "development" ? "http://localhost:9060" : "https://mattrax.app"),
      // KMS calls for the Apple MDM vendor key, signed outside the Worker.
      // The role and key come from the stack in infra/; copy its outputs here.
      AWS: bindings.federatedCredential({
        provider: "aws",
        roleArn: "arn:aws:iam::101829795063:role/mattrax-services-vendor",
        region: "us-east-1",
      }),
      // Federated credentials only work deployed, so development signs with a
      // throwaway in-memory key (see src/services/worker.ts).
      VENDOR_KEY_ARN: bindings.text(
        ctx.mode === "development"
          ? "in-memory"
          : "arn:aws:kms:us-east-1:101829795063:key/mrk-70e91f38548f49bb922092f035768c23",
      ),
      // Stripe billing for hosted tenants. Set as Worker secrets, or in .dev.vars
      // for development. STRIPE_API_KEY is the runtime restricted key;
      // STRIPE_WEBHOOK_SECRET signs the tenant subscription events Stripe sends to /services/api/stripe/webhook.
      // Each hosted tenant is its own Stripe customer; no account is ever a customer.
      // Prices are found at runtime by their lookup keys (src/services/stripe.ts).
      STRIPE_API_KEY: bindings.secret(),
      STRIPE_WEBHOOK_SECRET: bindings.secret(),
      // JSON array of the key IDs of the servers Mattrax hosts (Mattrax Cloud's
      // key ID is on its /api/v1/health). Their tenants are billed.
      HOSTED_SERVER_KEYS: bindings.text(JSON.stringify([])),
      // Per-IP bursts on open endpoints, such as the vendor certificate upload.
      BURST_LIMIT: bindings.rateLimit({ namespace: "1001", simple: { limit: 10, period: 60 } }),
      // Better Auth's sign-in and API limits: strict for codes and passkeys, general otherwise.
      AUTH_STRICT: bindings.rateLimit({ namespace: "1002", simple: { limit: 5, period: 60 } }),
      AUTH_LIMIT: bindings.rateLimit({ namespace: "1003", simple: { limit: 100, period: 60 } }),
      // Signs Better Auth's sessions, OAuth codes and state. Set as a Worker secret, or in .dev.vars.
      BETTER_AUTH_SECRET: bindings.secret(),
    },
  },
}));