import { bindings, defineConfig } from "cf/config";
import type { InferEnv, UnwrapConfig } from "cf/config";

export const webWorker = {
  name: "mattrax",
  compatibilityDate: "2026-10-06",
  compatibilityFlags: ["nodejs_compat"],
  entrypoint: new URL("./src/server/index.ts", import.meta.url).pathname,
  domains: ["e.mattrax.app"],
  previewUrls: false,
  // Workers Logs + real-time Issues for dashboard and proxy failures.
  observability: { enabled: true, issues: { enabled: true } },
  // The web Worker is global: it renders the public shell and keeps the /api,
  // /mdm and /scim proxy routes for development, previews and self-hosting.
  // Production publishes those paths as Workers routes on `mattrax-api`, so a
  // browser or device request skips this Worker entirely; SSR still uses the
  // `API` service binding. Docs and static assets come from the edge closest
  // to the visitor, and only requests that need it cross to us-east-1, where
  // the API Worker is pinned near the database.
  placement: { mode: "off" as const },
  // `robots.txt` and `sitemap.xml` are generated per request so they advertise
  // the origin the visitor actually used; self-hosted, preview and custom
  // domains never inherit `mattrax.app`. Everything else still comes straight
  // from the asset layer.
  assets: { runWorkerFirst: ["/robots.txt", "/sitemap.xml"] },
  env: {
    API: bindings.worker({ worker: "mattrax-api" }),
    /** Optional fast path; see `useBootstrapSecret` below. */
    /**
     * Must be byte-identical to `mattrax-api`'s `AUTH_SECRET`: this Worker uses
     * it to verify the short-lived SSR bootstrap token, so authenticated HTML
     * needs no service-binding call on a warm token. A missing or mismatched
     * secret falls back to bootstrap and logs one error per isolate, which
     * Workers Issues groups. Self-hosted deployments inherit it from
     * `AUTH_SECRET` via `apps/docker`.
     */
    /** Public PostHog project key and ingestion host, injected into the HTML shell. */
    POSTHOG_KEY: bindings.secret(),
    POSTHOG_HOST: bindings.text("https://us.i.posthog.com"),
    /**
     * Optional PostHog ingestion proxy, for example
     * `https://services.mattrax.app/ingest`. Empty posts directly to
     * POSTHOG_HOST; set it only after the services Worker proxy is enabled.
     */
    POSTHOG_PROXY_URL: bindings.text(process.env.POSTHOG_PROXY_URL ?? ""),
    /**
     * Optional support form or calendar booking URL. Empty means the app uses
     * a mailto fallback, so there is never a dead support link.
     */
    SUPPORT_URL: bindings.text(process.env.SUPPORT_URL ?? ""),
    /**
     * `true` on the hosted Workers. The server-rendered About page hides the
     * self-hosted update check; it is a runtime binding, not a build flag.
     */
    MATTRAX_CLOUD: bindings.text(process.env.MATTRAX_CLOUD ?? ""),
  },
};

export type WebConfig = UnwrapConfig<typeof webWorker>;

export type WebEnv = InferEnv<WebConfig>;

export default defineConfig(({ isPreview }) => ({
  // The dashboard verifies SSR bootstrap tokens with the same secret as the
  // API. It is required rather than optional: a deployment without it would
  // silently fall back to a service-binding bootstrap on every page view, and
  // `cf deploy` refusing an unset secret is the correct failure.
  worker: {
    ...webWorker,
    // Previews get a generated host; production keeps the custom domain.
    domains: isPreview ? [] : webWorker.domains,
    previewUrls: isPreview,
    env: {
      ...webWorker.env,
      AUTH_SECRET: bindings.secret(),
      // A Preview cannot reach another Worker's Preview through a service
      // binding (it always resolves to that Worker's production deployment),
      // so the deploy passes the preview API's URL and the proxy prefers it.
      API: bindings.worker({
        worker: process.env.API_WORKER_NAME ?? "mattrax-api",
      }),
      API_URL: bindings.text(process.env.API_URL ?? ""),
    },
  },
}));
