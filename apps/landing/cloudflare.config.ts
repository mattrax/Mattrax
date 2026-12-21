import { defineConfig } from "cf/config";

export default defineConfig((ctx) => ({
  accountId: "f8b7c4b3e3ed4fb3d04a4264e21dd18e",
  worker: {
    name: "mattrax",
    compatibilityDate: "2026-12-19",
    compatibilityFlags: ["nodejs_compat"],
    domains: ["mattrax.app"],
    workersDev: false,
    observability: { enabled: true },
    // The site is prerendered into static assets. Cloudflare serves matching
    // pages and files from its edge cache; the Solid Start handler runs for the
    // PostHog reverse proxy and any requests that do not match an asset.
    entrypoint: "virtual:solid-ssr-handler",
    assets: {
      // In development there are no prerendered HTML assets, so unmatched
      // requests must reach the Solid Start dev handler instead of 404.html.
      notFoundHandling: ctx.mode === "development" ? "none" : "404-page",
      runWorkerFirst: ["/ph_4DkU/*"],
    },
  },
}));
