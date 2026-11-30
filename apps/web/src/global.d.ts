/// <reference types="vite/client" />

import type { PostHogBrowserConfig } from "~/lib/posthog-config";

declare global {
  /** Replaced at build time by `vite.config.ts`; read through `~/lib/deployment`. */
  const __MATTRAX_BUILD_ID__: string;
  /** Replaced at build time with the release version. */
  const __MATTRAX_VERSION__: string;

  interface Window {
    /** True on the hosted product; injected by the SSR shell before hydration. */
    __MATTRAX_CLOUD__?: boolean;
    /** The server release version; mirrors the build-time constant. */
    __MATTRAX_VERSION__?: string;
    /** Public PostHog config injected by the SSR shell; decoded by `~/lib/posthog`. */
    __MATTRAX_POSTHOG__?: PostHogBrowserConfig;
    /** Deployment support or calendar URL injected by the SSR shell. */
    __MATTRAX_SUPPORT__?: {
      url: string;
    };
  }
}

export {};
