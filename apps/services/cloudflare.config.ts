import { bindings, defineConfig, triggers } from "cf/config";

/**
 * The services Worker owns billing, the PostHog ingestion proxy and
 * vendor-signed APNs identities.
 *
 * APNs delivery still runs on the legacy Railway service. Until that cutover,
 * this Worker takes billing, identity-signing and ingest routes on the services
 * hostname so the same origin can keep serving `/v1/apns/push`. Once the push
 * queue moves into the application binary, promote it to a Custom Domain.
 */
const servicesOrigin = (() => {
  try {
    return new URL(process.env.MATTRAX_SERVICES_ORIGIN ?? "https://services.mattrax.app");
  } catch {
    return new URL("https://services.mattrax.app");
  }
})();

const servicesZone =
  process.env.MATTRAX_ZONE?.trim() ||
  (() => {
    const labels = servicesOrigin.host.split(".");

    return labels.length > 2 ? labels.slice(1).join(".") : servicesOrigin.host;
  })();

const servicesRoutes =
  servicesOrigin.protocol === "https:"
    ? [
        "/api/platform/billing/*",
        "/v1/billing/hosted/*",
        "/v1/apns/identity/*",
        "/v1/deployment/*",
        "/api/v1/billing/webhook",
        "/ingest/*",
      ].map((path) =>
        triggers.fetch({ pattern: `${servicesOrigin.host}${path}`, zone: servicesZone }),
      )
    : [];

const servicesWorker = {
  name: "mattrax-services",
  compatibilityDate: "2026-10-06",
  // Billing is fetch and WebCrypto only; omitting nodejs_compat keeps the
  // Worker bundle honest about not importing `node:http2` or the APNs relay.
  compatibilityFlags: [],
  entrypoint: new URL("./src/worker.ts", import.meta.url).pathname,
  workersDev: false,
  previewUrls: true,
  observability: { enabled: true, issues: { enabled: true } },
  triggers: servicesRoutes,
  env: {
    DB: bindings.d1({
      name: process.env.MATTRAX_SERVICES_D1_NAME ?? "mattrax-services",
      ...(process.env.MATTRAX_SERVICES_D1_ID ? { id: process.env.MATTRAX_SERVICES_D1_ID } : {}),
    }),
    /** Stripe API key. A Worker secret; never a text binding or source value. */
    STRIPE_SECRET_KEY: bindings.secret(),
    STRIPE_WEBHOOK_SECRET: bindings.secret(),
    STRIPE_DEVICE_MONTHLY_PRICE_ID: bindings.secret(),
    STRIPE_LICENSE_PRICE_ID: bindings.secret(),
    /** Shared Cloud-to-services bearer and hosted billing token. */
    SERVICES_TOKEN: bindings.secret(),
    /** Application origin that receives entitlement updates. */
    MATTRAX_CLOUD_URL: bindings.secret(),
    /**
     * Development-only opt-in for a plaintext loopback `MATTRAX_CLOUD_URL`.
     * Never set this on a hosted deployment.
     */
    MATTRAX_ALLOW_INSECURE_CLOUD_URL: bindings.text(
      process.env.MATTRAX_ALLOW_INSECURE_CLOUD_URL ?? "",
    ),
    /** Same JSON plan catalogue the application enforces. */
    MATTRAX_PLAN_LIMITS: bindings.secret(),
    /** Product analytics; unset disables both delivery and the proxy. */
    POSTHOG_KEY: bindings.secret(),
    POSTHOG_HOST: bindings.text(process.env.POSTHOG_HOST ?? "https://us.i.posthog.com"),
    POSTHOG_ENVIRONMENT: bindings.secret(),
    MATTRAX_RELEASE: bindings.text(process.env.MATTRAX_RELEASE ?? ""),
    /**
     * Privacy-preserving ingestion proxy. Disabled unless explicitly enabled;
     * browsers and APIs continue to post directly to PostHog otherwise.
     */
    POSTHOG_PROXY_ENABLED: bindings.text(process.env.POSTHOG_PROXY_ENABLED ?? "false"),
    POSTHOG_UPSTREAM_HOST: bindings.text(
      process.env.POSTHOG_UPSTREAM_HOST ?? "https://us.i.posthog.com",
    ),
    /** Apple MDM vendor identity used to sign self-hosted APNs CSRs. */
    CLOUD_APPLE_VENDOR_CERT: bindings.secret(),
    CLOUD_APPLE_VENDOR_KEY: bindings.secret(),
  },
};

export default defineConfig(({ isPreview }) => ({
  worker: {
    ...servicesWorker,
    previewUrls: isPreview,
    // A preview must not claim the production billing hostname.
    triggers: isPreview ? [] : servicesRoutes,
  },
}));
