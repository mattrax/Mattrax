import type { PostHogBrowserConfig } from "./posthog-config";

export type { PostHogBrowserConfig };

/** Classify the public host so browser and server events share one filter. */
export const postHogEnvironment = (hostname: string): string => {
  if (hostname === "localhost" || hostname === "127.0.0.1" || hostname.endsWith(".localhost"))
    return "development";

  if (hostname.endsWith(".workers.dev")) return "preview";

  return "production";
};

const configs = new WeakMap<Request, PostHogBrowserConfig>();

/** Store the public PostHog config for the current document render. */
export const setPostHogConfig = (request: Request, config: PostHogBrowserConfig): void => {
  configs.set(request, config);
};

export const getPostHogConfig = (request: Request): PostHogBrowserConfig | undefined =>
  configs.get(request);
