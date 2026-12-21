import { bindings, defineConfig } from "cf/config";

const EMAIL_FROM = "hello@mattrax.app";

export default defineConfig((ctx) => ({
  accountId: "f8b7c4b3e3ed4fb3d04a4264e21dd18e",
  worker: {
    name: "mattrax",
    compatibilityDate: "2026-12-19",
    compatibilityFlags: ["nodejs_compat"],
    domains: ["mattrax.app"],
    workersDev: false,
    observability: {
      enabled: true,
      issues: { enabled: true },
    },
    // The site is prerendered into static assets. Cloudflare serves matching
    // pages and files from its edge cache; the Solid Start handler runs for the
    // PostHog reverse proxy, the hosted services under /services and any
    // requests that do not match an asset.
    entrypoint: "virtual:solid-ssr-handler",
    assets: {
      // In development there are no prerendered HTML assets, so unmatched
      // requests must reach the Solid Start dev handler instead of 404.html.
      notFoundHandling: ctx.mode === "development" ? "none" : "404-page",
      runWorkerFirst: ["/ph_4DkU/*", "/services/*"],
    },
    env: {
      // Hosted services (/services/api). Tables are created by the SQL files
      // in migrations/. The database's primary is in Eastern North America.
      DB: bindings.d1({ id: "989221c1-bf46-47f0-bf72-d05646773465", name: "mattrax" }),
      EMAIL: bindings.sendEmail({ allowedSenderAddresses: [EMAIL_FROM] }),
      EMAIL_FROM: bindings.text(EMAIL_FROM),
      PUBLIC_URL: bindings.text(ctx.mode === "development" ? "http://localhost:9060" : "https://mattrax.app"),
      // Public Turnstile site key. Development uses Cloudflare's always-pass test key.
      TURNSTILE_SITE_KEY: bindings.text(
        ctx.mode === "development" ? "1x00000000000000000000AA" : "0x4AAAAAAG6FkskcY_Q5y1aE",
      ),
      TURNSTILE_SECRET: bindings.secret(),
      // Apple MDM vendor certificate and its private key (PEM). They sign
      // tenant push certificate requests and never leave the Worker.
      APPLE_VENDOR_CERT: bindings.secret(),
      APPLE_VENDOR_KEY: bindings.secret(),
    },
  },
}));
