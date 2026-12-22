import { bindings, defineConfig, triggers } from "cf/config";

export default defineConfig((ctx) => ({
  accountId: "f8b7c4b3e3ed4fb3d04a4264e21dd18e",
  worker: {
    name: "mattrax",
    compatibilityDate: "2026-12-19",
    // webcrypto_modern_algorithms: ML-DSA-65 for signed Services requests.
    compatibilityFlags: ["nodejs_compat", "webcrypto_modern_algorithms"],
    domains: ["mattrax.app"],
    workersDev: false,
    observability: {
      enabled: true,
      issues: { enabled: true },
    },
    // The site is prerendered into static assets. Cloudflare serves matching
    // pages and files from its edge cache; the Solid Start handler runs for the
    // PostHog reverse proxy, the hosted services under /services and any
    // requests that do not match an asset. src/entry.ts wraps it to add the
    // daily cron.
    entrypoint: "./src/entry.ts",
    assets: {
      // In development there are no prerendered HTML assets, so unmatched
      // requests must reach the Solid Start dev handler instead of 404.html.
      notFoundHandling: ctx.mode === "development" ? "none" : "404-page",
      runWorkerFirst: ["/ph_4DkU/*", "/services", "/services/*", "/.well-known/openid-configuration"],
    },
    // Vendor certificate renewal (see src/services/vendor.ts), heartbeat metering and link notices.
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
      // Stripe billing for organisations and tenant links. Set as Worker secrets, or in .dev.vars
      // for development. STRIPE_API_KEY is the runtime restricted key;
      // STRIPE_WEBHOOK_SECRET is the webhook signing secret (Better Auth's Stripe plugin receives events at /services/auth/stripe/webhook).
      STRIPE_API_KEY: bindings.secret(),
      STRIPE_WEBHOOK_SECRET: bindings.secret(),
      // The $10/month self-hosted price and the metered Cloud device price. The
      // deploy workflow syncs Stripe and passes their IDs here; local builds
      // fall back to placeholders.
      STRIPE_PRICE_SELF_HOSTED: bindings.text(
        process.env.STRIPE_PRICE_SELF_HOSTED ?? "price_REPLACE_WITH_SELF_HOSTED_PRICE_ID",
      ),
      STRIPE_PRICE_CLOUD_DEVICE: bindings.text(
        process.env.STRIPE_PRICE_CLOUD_DEVICE ?? "price_REPLACE_WITH_CLOUD_DEVICE_PRICE_ID",
      ),
      // JSON map of platform origin to its attestation key: the key ID and the
      // standard base64 raw ML-DSA-65 public key. The Cloud server holds the
      // private half in MATTRAX_CLOUD_PLATFORM_KEY. Links from these origins are hosted.
      PLATFORM_KEYS: bindings.text(
        JSON.stringify({
          "https://manage.mattrax.app": { keyId: "sha256:096dd4c5d139819acee651be4054329aafc4a750d23d679dfb365c324cb7254d", publicKey: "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" },
        }),
      ),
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