import type { Properties } from "posthog-js";

// Public write-only token for the PostHog project the landing site also uses.
const POSTHOG_PROJECT_TOKEN = "phc_km6c3xJE1jZA0IgkhIwUAM9TQwpE1leC170mCehQG6v";
const POSTHOG_UI_HOST = "https://us.posthog.com";
// Served by the server's `analytics` proxy, which only exists in Cloud mode.
// Paths are sent base64url-encoded because filter lists block PostHog's
// endpoint paths on any domain.
const POSTHOG_PROXY_PREFIX = "/ph_4DkU";

/**
 * Initializes PostHog web analytics and exception autocapture when the server
 * runs in Mattrax Cloud mode.
 *
 * The server embeds its configuration in the document at startup, so this
 * reads it without a request. Self-hosted servers report analytics as
 * disabled, so PostHog's chunks are never downloaded.
 */
export function initAnalytics(): void {
  if (!analyticsEnabled()) return;
  const whenIdle = () => {
    if ("requestIdleCallback" in window) requestIdleCallback(loadPostHog, { timeout: 3000 });
    else setTimeout(loadPostHog, 1);
  };
  if (document.readyState === "complete") whenIdle();
  else window.addEventListener("load", whenIdle, { once: true });
}

/** Reads the server's configuration from the document it was embedded in. */
function analyticsEnabled(): boolean {
  const element = document.getElementById("mattrax-config");
  if (!element?.textContent) return false;
  try {
    const config: unknown = JSON.parse(element.textContent);
    return (
      typeof config === "object" &&
      config !== null &&
      "analytics" in config &&
      config.analytics === true
    );
  } catch {
    // A malformed configuration must never break the app.
    return false;
  }
}

function loadPostHog(): void {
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
          url.pathname = `${POSTHOG_PROXY_PREFIX}/${encodePath(path)}`;
          return url;
        },
        ui_host: POSTHOG_UI_HOST,
        defaults: "2026-08-30",
        disable_external_dependency_loading: true,
        person_profiles: "identified_only",
        disable_surveys: true,
        advanced_disable_flags: true,
        disable_session_recording: true,
        // Pages show account emails and tenant names, so clicks and their
        // element text are not captured. Pageviews are enough for web analytics.
        autocapture: false,
        capture_dead_clicks: false,
        enable_heatmaps: false,
        capture_exceptions: true,
        capture_performance: { web_vitals: true },
        before_send: (event) => {
          if (!event) return null;
          const origin = window.location.origin;
          event.properties = redact(event.properties, origin);
          if (event.$set) event.$set = redact(event.$set, origin);
          if (event.$set_once) event.$set_once = redact(event.$set_once, origin);
          return event;
        },
      });
    })
    // Analytics must never break the app, so a failed load is ignored.
    .catch(() => undefined);
}

export function encodePath(path: string): string {
  return btoa(path).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
}

/**
 * Query strings carry sign-in state and device codes, and enrollment and
 * approval paths carry tokens, so URLs on this origin are reduced to a
 * redacted path before an event leaves the browser.
 */
export function redact(properties: Properties, origin: string): Properties {
  const result: Properties = { ...properties };
  for (const [key, value] of Object.entries(result)) {
    if (typeof value !== "string") continue;
    if (value.startsWith(origin)) {
      const url = new URL(value);
      result[key] = `${url.origin}${redactPath(url.pathname)}`;
    } else if (key.endsWith("pathname")) {
      result[key] = redactPath(value);
    }
  }
  return result;
}

export function redactPath(path: string): string {
  return path
    .replace(/^\/enroll\/[^/]+/, "/enroll/:tenant")
    .replace(/^\/approvals\/[^/]+/, "/approvals/:id");
}
