// Public write-only PostHog project token. Requests are routed through the
// Worker's /ph_4DkU reverse proxy to avoid ad blockers.
const POSTHOG_PROJECT_TOKEN = "phc_p4ybAvaYqJojhuZD0dVGExGoCCqbWViGzlxQc0AuWUv";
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

  void import("posthog-js")
    .then(({ default: posthog }) => {
      posthog.init(POSTHOG_PROJECT_TOKEN, {
        api_host: POSTHOG_PROXY_PATH,
        ui_host: POSTHOG_UI_HOST,
        defaults: "2026-08-30",
        person_profiles: "identified_only",
        capture_exceptions: true,
        capture_performance: { web_vitals: true },
      });
    })
    .catch((error) => {
      if (import.meta.env.DEV) console.error("Failed to load PostHog", error);
    });
}
