declare const _default: ({ isPreview }: import("cf/config").ConfigContext) => {
    worker: {
        name: string;
        compatibilityDate: string;
        compatibilityFlags: never[];
        entrypoint: string;
        workersDev: boolean;
        observability: {
            enabled: boolean;
            issues: {
                enabled: boolean;
            };
        };
        env: {
            DB: import("cf/config").D1Binding;
            /** Stripe API key. A Worker secret; never a text binding or source value. */
            STRIPE_SECRET_KEY: import("cf/config").SecretBinding;
            STRIPE_WEBHOOK_SECRET: import("cf/config").SecretBinding;
            STRIPE_DEVICE_MONTHLY_PRICE_ID: import("cf/config").SecretBinding;
            STRIPE_LICENSE_PRICE_ID: import("cf/config").SecretBinding;
            /** Shared Cloud-to-services bearer and hosted billing token. */
            SERVICES_TOKEN: import("cf/config").SecretBinding;
            /** Application origin that receives entitlement updates. */
            MATTRAX_CLOUD_URL: import("cf/config").SecretBinding;
            /**
             * Development-only opt-in for a plaintext loopback `MATTRAX_CLOUD_URL`.
             * Never set this on a hosted deployment.
             */
            MATTRAX_ALLOW_INSECURE_CLOUD_URL: import("cf/config").TextBinding<string>;
            /** Same JSON plan catalogue the application enforces. */
            MATTRAX_PLAN_LIMITS: import("cf/config").SecretBinding;
            /** Product analytics; unset disables both delivery and the proxy. */
            POSTHOG_KEY: import("cf/config").SecretBinding;
            POSTHOG_HOST: import("cf/config").TextBinding<string>;
            POSTHOG_ENVIRONMENT: import("cf/config").SecretBinding;
            MATTRAX_RELEASE: import("cf/config").TextBinding<string>;
            /**
             * Privacy-preserving ingestion proxy. Disabled unless explicitly enabled;
             * browsers and APIs continue to post directly to PostHog otherwise.
             */
            POSTHOG_PROXY_ENABLED: import("cf/config").TextBinding<string>;
            POSTHOG_UPSTREAM_HOST: import("cf/config").TextBinding<string>;
            /** Apple MDM vendor identity used to sign self-hosted APNs CSRs. */
            CLOUD_APPLE_VENDOR_CERT: import("cf/config").SecretBinding;
            CLOUD_APPLE_VENDOR_KEY: import("cf/config").SecretBinding;
        };
        previewUrls: boolean;
        triggers: import("cf/config").FetchTrigger[];
    };
};
export default _default;
