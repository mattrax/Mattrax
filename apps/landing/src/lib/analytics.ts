// Public write-only PostHog project token. Requests are routed through the
// Worker's /ph_4DkU reverse proxy to avoid ad blockers.
const POSTHOG_PROJECT_TOKEN = "phc_km6c3xJE1jZA0IgkhIwUAM9TQwpE1leC170mCehQG6v";
const POSTHOG_PROXY_PATH = "/ph_4DkU";
const POSTHOG_UI_HOST = "https://us.posthog.com";

/**
 * Initializes PostHog web analytics and exception autocapture in the browser.
 *
 * PostHog runs after hydration, so the first pageview and later client-side
 * route changes are captured through its history integration. Call this once
 * from the app root.
 */
export function initAnalytics(): void {
  if (typeof window === "undefined") return;

  // The no-external build never downloads extension scripts from PostHog at
  // runtime. The extensions this site uses are bundled into the same hashed
  // chunk instead, so they are cached with the rest of the build and only
  // change when Dependabot bumps posthog-js. They register themselves on
  // import and must load before init.
  void Promise.all([
    import("posthog-js/dist/module.no-external"),
    import("posthog-js/dist/surveys"),
    import("posthog-js/dist/exception-autocapture"),
    import("posthog-js/dist/web-vitals-with-attribution"),
  ])
    .then(([{ default: posthog }]) => {
      posthog.init(POSTHOG_PROJECT_TOKEN, {
        api_host: POSTHOG_PROXY_PATH,
        ui_host: POSTHOG_UI_HOST,
        defaults: "2026-08-30",
        disable_external_dependency_loading: true,
        person_profiles: "identified_only",
        capture_exceptions: true,
        capture_performance: { web_vitals: true },
      });
    })
    .catch((error) => {
      if (import.meta.env.DEV) console.error("Failed to load PostHog", error);
    });
}
