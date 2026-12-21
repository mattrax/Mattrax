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
      runWorkerFirst: ["/ph_4DkU/*", "/services/*"],
    },
    // Vendor certificate renewal (see src/services/vendor.ts).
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
      // Stripe billing for tenant links. Set as Worker secrets, or in .dev.vars
      // for development. STRIPE_API_KEY is the runtime restricted key;
      // STRIPE_WEBHOOK_SECRET is the webhook signing secret.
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
      // JSON map of platform key ID to standard base64 raw ML-DSA-65 public key,
      // such as {"platform:1":"..."}. Platform keys sign /internal/cloud/* calls.
      PLATFORM_KEYS: bindings.text(process.env.PLATFORM_KEYS ?? "{}"),
      // Per-IP bursts on open endpoints, such as the vendor certificate upload.
      BURST_LIMIT: bindings.rateLimit({ namespace: "1001", simple: { limit: 10, period: 60 } }),
    },
  },
}));