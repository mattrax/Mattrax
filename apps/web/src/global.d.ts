/// <reference types="vite/client" />

import type { PostHogBrowserConfig } from "~/lib/posthog-config";

declare global {
  /** Replaced at build time by `vite.config.ts`; read through `~/lib/deployment`. */
  const __MATTRAX_BUILD_ID__: string;

  interface Window {
    /** Public PostHog config injected by the SSR shell; decoded by `~/lib/posthog`. */
    __MATTRAX_POSTHOG__?: PostHogBrowserConfig;
    /** Deployment support or calendar URL injected by the SSR shell. */
    __MATTRAX_SUPPORT__?: {
      url: string;
    };
  }
}

export {};
