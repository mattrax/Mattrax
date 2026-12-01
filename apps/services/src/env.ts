import type { PlanLimitsConfig } from "@mattrax/enterprise-core/plan-limits-config";
import { parsePlanLimits } from "@mattrax/enterprise-core/plan-limits-config";

/** Bindings and secrets declared by `cloudflare.config.ts` for the services Worker. */
export type ServicesWorkerEnv = {
  readonly DB: D1Database;
  readonly STRIPE_SECRET_KEY?: string;
  readonly STRIPE_WEBHOOK_SECRET?: string;
  readonly STRIPE_DEVICE_MONTHLY_PRICE_ID?: string;
  readonly STRIPE_LICENSE_PRICE_ID?: string;
  readonly SERVICES_TOKEN?: string;
  readonly MATTRAX_CLOUD_URL?: string;
  /** Development-only opt-in for a plaintext loopback `MATTRAX_CLOUD_URL`. */
  readonly MATTRAX_ALLOW_INSECURE_CLOUD_URL?: string;
  readonly MATTRAX_PLAN_LIMITS?: string;
  readonly POSTHOG_KEY?: string;
  readonly POSTHOG_HOST?: string;
  readonly POSTHOG_ENVIRONMENT?: string;
  readonly MATTRAX_RELEASE?: string;
  readonly POSTHOG_PROXY_ENABLED?: string;
  readonly POSTHOG_UPSTREAM_HOST?: string;
  /** Apple MDM vendor certificate/key used to sign self-hosted APNs CSRs. */
  readonly CLOUD_APPLE_VENDOR_CERT?: string;
  readonly CLOUD_APPLE_VENDOR_KEY?: string;
};

/** Runtime configuration derived from bindings; empty strings mean "unset". */
export type ServicesRuntimeConfig = {
  readonly stripeKey?: string;
  readonly webhookSecret?: string;
  readonly servicesToken?: string;
  readonly cloudUrl?: string;
  /** True only when the deployment explicitly opts into loopback HTTP. */
  readonly allowInsecureCloudUrl: boolean;
  readonly deviceMonthlyPriceId?: string;
  readonly licensePriceId?: string;
  readonly planLimits: PlanLimitsConfig | undefined;
  readonly postHogKey?: string;
  readonly postHogHost?: string;
  readonly postHogEnvironment?: string;
  readonly release?: string;
  readonly postHogProxyEnabled: boolean;
  readonly postHogUpstream?: string;
  readonly appleVendorCert?: string;
  readonly appleVendorKey?: string;
};

const text = (value: string | undefined): string | undefined => {
  const trimmed = value?.trim();

  return trimmed ? trimmed : undefined;
};

export const servicesRuntimeConfig = (env: ServicesWorkerEnv): ServicesRuntimeConfig => {
  const upstream = text(env.POSTHOG_UPSTREAM_HOST);

  return {
    stripeKey: text(env.STRIPE_SECRET_KEY),
    webhookSecret: text(env.STRIPE_WEBHOOK_SECRET),
    servicesToken: text(env.SERVICES_TOKEN),
    cloudUrl: text(env.MATTRAX_CLOUD_URL),
    allowInsecureCloudUrl: /^(1|true|yes|on)$/i.test(
      env.MATTRAX_ALLOW_INSECURE_CLOUD_URL?.trim() ?? "",
    ),
    deviceMonthlyPriceId: text(env.STRIPE_DEVICE_MONTHLY_PRICE_ID),
    licensePriceId: text(env.STRIPE_LICENSE_PRICE_ID),
    planLimits: parsePlanLimits(env.MATTRAX_PLAN_LIMITS),
    postHogKey: text(env.POSTHOG_KEY),
    postHogHost: text(env.POSTHOG_HOST),
    postHogEnvironment: text(env.POSTHOG_ENVIRONMENT),
    release: text(env.MATTRAX_RELEASE),
    postHogProxyEnabled: /^(1|true|yes|on)$/i.test(env.POSTHOG_PROXY_ENABLED?.trim() ?? ""),
    postHogUpstream: upstream ?? "https://us.i.posthog.com",
    appleVendorCert: text(env.CLOUD_APPLE_VENDOR_CERT),
    appleVendorKey: text(env.CLOUD_APPLE_VENDOR_KEY),
  };
};
