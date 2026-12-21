import { encodePostHogPath, POSTHOG_PROXY_PREFIX } from "./posthog-path";

// Public write-only PostHog project token. Requests are routed through the
// Worker's reverse proxy with encoded paths to avoid ad blockers.
const POSTHOG_PROJECT_TOKEN = "phc_km6c3xJE1jZA0IgkhIwUAM9TQwpE1leC170mCehQG6v";
const POSTHOG_UI_HOST = "https://us.posthog.com";

/**
 * Initializes PostHog web analytics and exception autocapture in the browser.
 *
 * PostHog loads once the page has finished loading and the main thread is
 * idle, so its chunks never compete with the page's own resources or delay
 * the largest contentful paint. The first pageview and later client-side
 * route changes are captured through its history integration. Call this once
 * from the app root.
 */
export function initAnalytics(): void {
  if (typeof window === "undefined") return;
  // Service links are capabilities: their URLs must not reach analytics.
  if (window.location.pathname.startsWith("/services/")) return;

  const whenIdle = () => {
    if ("requestIdleCallback" in window) requestIdleCallback(loadPostHog, { timeout: 3000 });
    else setTimeout(loadPostHog, 1);
  };
  if (document.readyState === "complete") whenIdle();
  else window.addEventListener("load", whenIdle, { once: true });
}

function loadPostHog(): void {

  // The no-external build never downloads extension scripts from PostHog at
  // runtime. The extensions this site uses are bundled into the same hashed
  // chunk instead, so they are cached with the rest of the build and only
  // change when Dependabot bumps posthog-js. They register themselves on
  // import and must load before init.
  void Promise.all([
    import("posthog-js/dist/module.no-external"),
    import("posthog-js/dist/exception-autocapture"),
    import("posthog-js/dist/web-vitals-with-attribution"),
  ])
    .then(([{ default: posthog }]) => {
      posthog.init(POSTHOG_PROJECT_TOKEN, {
        api_host: POSTHOG_PROXY_PREFIX,
        rewriteRequestPath: (url) => {
          if (url.origin !== window.location.origin) return url;
          if (!url.pathname.startsWith(`${POSTHOG_PROXY_PREFIX}/`)) return url;
          const path = url.pathname.slice(POSTHOG_PROXY_PREFIX.length);
          url.pathname = `${POSTHOG_PROXY_PREFIX}/${encodePostHogPath(path)}`;
          return url;
        },
        ui_host: POSTHOG_UI_HOST,
        defaults: "2026-08-30",
        disable_external_dependency_loading: true,
        person_profiles: "identified_only",
        // The site has no surveys or feature flags. Without these PostHog still
        // asks the API for them after it loads.
        disable_surveys: true,
        advanced_disable_flags: true,
        capture_exceptions: true,
        capture_performance: { web_vitals: true },
      });
    })
    .catch((error: unknown) => {
      if (import.meta.env.DEV) console.error("Failed to load PostHog", error);
    });
}
