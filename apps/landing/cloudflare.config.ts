import { defineConfig } from "cf/config";

export default defineConfig({
  accountId: "f8b7c4b3e3ed4fb3d04a4264e21dd18e",
  worker: {
    name: "mattrax-landing",
    entrypoint: "virtual:solid-ssr-handler",
    compatibilityDate: "2026-12-19",
    compatibilityFlags: ["nodejs_compat"],
    domains: ["landing.mattrax.app"],
    workersDev: false,
    observability: { enabled: true },
  },
});