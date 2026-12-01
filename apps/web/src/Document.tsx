import { HydrationScript, getRequestEvent, isServer } from "@solidjs/web";
import {
  APPLE_STARTUP_IMAGES,
  PWA_MANIFEST,
  PWA_APPLE_TOUCH_ICON,
  appleStartupMedia,
} from "~/lib/pwa";
import type { JSX } from "@solidjs/web";
import { DEPLOYMENT_ID, SERVER_VERSION } from "~/lib/deployment";
import { DEPLOYMENT_META_NAME } from "~/lib/deployment-meta";
import { getDeploymentConfig } from "~/lib/deployment-config-store";
import { requiresJavaScript } from "~/lib/public-routes";
import { getPreloadedSession } from "~/lib/session-store";
import { clientRegistrationNonce, getRegistrationNonce } from "~/lib/registration-nonce";
import { getPostHogConfig } from "~/lib/posthog-config-store";
import { getSupportConfig } from "~/lib/support-config-store";
import { SITE_DEFAULT_ORIGIN, organizationStructuredData } from "~/lib/site";
import { THEME_COLOURS, themeBootstrapScript } from "~/lib/theme";

/** The HTML shell for the app, rendered once on the server. */
export default function Document(props: { children?: JSX.Element }) {
  // Hand the server's preloaded session to the browser before hydration. Without
  // it the first client render starts signed out while the server rendered the
  // signed-in shell, which makes Solid detach and duplicate the layout.
  const request = isServer ? getRequestEvent()!.request : undefined;
  const url = request ? new URL(request.url) : undefined;

  // The document is server-rendered; the `window` branch keeps it coherent if a
  // client ever renders it (and mirrors `siteOrigin()` in `app.tsx`).
  const pathname =
    url?.pathname ?? (typeof window === "undefined" ? undefined : window.location.pathname);

  const origin =
    url?.origin ?? (typeof window === "undefined" ? SITE_DEFAULT_ORIGIN : window.location.origin);

  // Without a request there is nothing to classify; show the notice, which is
  // the safe answer for a client that cannot hydrate.
  const needsJavaScript = pathname === undefined || requiresJavaScript(pathname);
  const preloaded = request ? getPreloadedSession(request) : undefined;
  const serialized = preloaded === undefined ? undefined : JSON.stringify(preloaded);

  // On the client the config is the value the server already injected into
  // this head. Reading it back (rather than leaving it undefined) keeps the
  // rendered node list identical on both sides; omitting these scripts during
  // hydration walks past a missing sibling and aborts the whole document.
  const posthog = request
    ? getPostHogConfig(request)
    : typeof window === "undefined"
      ? undefined
      : window.__MATTRAX_POSTHOG__;

  const serializedPostHog = posthog === undefined ? undefined : JSON.stringify(posthog);

  const support = request
    ? getSupportConfig(request)
    : typeof window === "undefined"
      ? undefined
      : window.__MATTRAX_SUPPORT__;

  const serializedSupport = support === undefined ? undefined : JSON.stringify(support);

  // The server decided this before rendering; reading it back on the client
  // keeps the node list identical during hydration.
  const cloud = request
    ? getDeploymentConfig(request)?.cloud
    : typeof window === "undefined"
      ? undefined
      : window.__MATTRAX_CLOUD__;

  // A sign-up page render minted this nonce and set the matching cookie. The
  // client needs the same value after hydration to keep the hidden input's
  // `nonce` attribute intact.
  const registrationNonce = request
    ? getRegistrationNonce(request)
    : typeof window === "undefined"
      ? undefined
      : clientRegistrationNonce();

  const serializedRegistrationNonce =
    registrationNonce === undefined ? undefined : JSON.stringify(registrationNonce);

  return (
    <html lang="en">
      <head>
        <meta charset="utf-8" />
        <meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover" />
        {/* Read by the client's skew protection to tell which build rendered
            this tab; `GET /version` reports the build serving new requests. */}
        <meta name={DEPLOYMENT_META_NAME} content={DEPLOYMENT_ID} />
        {/* Lets operators verify browser analytics without reading Worker secrets. */}
        <meta name="mattrax-analytics" content={posthog === undefined ? "disabled" : "enabled"} />
        {/* The running server release; also injected for client code below. */}
        <meta name="mattrax-version" content={SERVER_VERSION} />
        <link rel="icon" href="/favicon.ico" />
        <link rel="icon" type="image/png" sizes="192x192" href="/assets/pwa/icon-192.png" />
        <link rel="manifest" href={PWA_MANIFEST} />
        <link rel="apple-touch-icon" sizes="180x180" href={PWA_APPLE_TOUCH_ICON} />
        <meta name="apple-mobile-web-app-capable" content="yes" />
        <meta name="mobile-web-app-capable" content="yes" />
        <meta name="apple-mobile-web-app-title" content="Mattrax" />
        <meta name="apple-mobile-web-app-status-bar-style" content="black-translucent" />
        {APPLE_STARTUP_IMAGES.map((image) => (
          <link
            rel="apple-touch-startup-image"
            href={image.href}
            media={appleStartupMedia(image)}
          />
        ))}
        {/* Preload the exact font the stylesheet uses so first paint has the
            final metrics; a late font swap shifts the hero and the manifesto. */}
        <link
          rel="preload"
          href="/fonts/geist-latin-wght-normal.woff2"
          as="font"
          type="font/woff2"
          crossorigin=""
        />
        <link rel="ard" href="/.well-known/ard.json" />
        {/* Replaced by the theme bootstrap below before the first paint. */}
        <meta name="theme-color" content={THEME_COLOURS.light} />
        {/* The landing page is the only page that represents the whole
            organisation; docs pages carry their own BreadcrumbList. */}
        {pathname === "/" && (
          <script type="application/ld+json">
            {JSON.stringify(organizationStructuredData(origin)).replaceAll("<", String.raw`\u003c`)}
          </script>
        )}
        {/* The dashboard's no-JavaScript notice is an ordinary element, not a
            `<noscript>`: browsers parse `<noscript>` children as text while
            scripting is enabled, so Solid's hydration walker sees a missing
            child and abandons hydration on every route. Marking the document in
            the head lets CSS hide the notice before first paint when scripting
            is available. The timer brings it back if the client bundle never
            finishes hydrating, so a broken bundle still explains itself rather
            than leaving an empty shell. */}
        <script>
          {`document.documentElement.classList.add("js");setTimeout(function(){if(!document.documentElement.dataset.hydrated)document.documentElement.classList.remove("js")},10000);`}
        </script>
        {/* Resolve system/light/dark before the browser paints: the preference
            lives in localStorage, so this is the only flash-free point. It runs
            ahead of the hydration bundle and of the stylesheet-independent
            no-JavaScript notice below. */}
        <script>{themeBootstrapScript(preloaded?.subjectId)}</script>
        {/* Must run before the async client entry injected into this head. */}
        <HydrationScript />
        {serializedPostHog !== undefined && (
          <script>{`window.__MATTRAX_POSTHOG__=${serializedPostHog.replaceAll("<", String.raw`\u003c`)};`}</script>
        )}
        {serializedSupport !== undefined && (
          <script>{`window.__MATTRAX_SUPPORT__=${serializedSupport.replaceAll("<", String.raw`\u003c`)};`}</script>
        )}
        {cloud !== undefined && (
          <script>{`window.__MATTRAX_CLOUD__=${cloud ? "true" : "false"};`}</script>
        )}
      </head>

      <body>
        {/* The dashboard fetches devices, policies and enrollment data in the
            browser, so without JavaScript it has nothing to show. The notice is
            only emitted for those routes: the landing page, legal pages, 404
            page and docs are server-rendered and deliberately readable without
            it. Theme tokens and Tailwind classes keep it in the active theme;
            the script above tracks the stored preference. */}
        {needsJavaScript && (
          <div
            id="no-js-notice"
            class="[.js_&]:hidden fixed inset-0 z-50 flex items-center justify-center overflow-auto bg-background px-6 py-8 font-sans leading-relaxed text-foreground"
          >
            <div class="w-full max-w-104">
              <picture>
                <source
                  srcset="/assets/brand/mattrax.png"
                  media="(prefers-color-scheme: light)"
                  width="208"
                  height="32"
                />
                <img
                  src="/assets/brand/mattrax-white-208.png"
                  alt="Mattrax"
                  width="208"
                  height="32"
                  decoding="async"
                  class="h-4 w-auto"
                />
              </picture>
              <h1 class="mt-10 text-2xl font-semibold tracking-tight">Mattrax needs JavaScript</h1>
              <p class="mt-3 text-sm text-muted-foreground">
                The dashboard loads your devices, policies and enrollment data in the browser.
                Enable JavaScript for this site, then reload the page.
              </p>
              <ul class="mt-6 pl-4 text-muted-foreground">
                <li class="mb-1.5">
                  Chrome: Settings → Privacy and security → Site settings → JavaScript.
                </li>
                <li class="mb-1.5">Safari: Settings → Security → Enable JavaScript.</li>
                <li>Firefox: Settings → Privacy &amp; Security → Permissions.</li>
              </ul>
              <p class="mt-8 border-t border-border pt-5 text-muted-foreground">
                You can still read the{" "}
                <a href="/docs/" class="text-foreground">
                  documentation
                </a>{" "}
                or visit the{" "}
                <a href="/" class="text-foreground">
                  product site
                </a>
                . Support is{" "}
                <a href="mailto:hello@mattrax.app" class="text-foreground">
                  hello@mattrax.app
                </a>
                .
              </p>
            </div>
          </div>
        )}
        {props.children}
        {/* A sibling of the hydration root: passing the session through a node
            inside the app tree makes Solid treat it as part of the render and
            shifts the hydration keys. This carries the server's `me`/tenant
            snapshot (the signed-in user's own personal data) into private HTML
            that the Worker serves `private, no-store; vary: cookie`. */}
        {serialized !== undefined && (
          <script>{`window.__MATTRAX_SESSION__=${serialized.replaceAll("<", String.raw`\u003c`)};`}</script>
        )}
        {serializedRegistrationNonce !== undefined && (
          <script>{`window.__MATTRAX_REGISTRATION_NONCE__=${serializedRegistrationNonce};`}</script>
        )}
      </body>
    </html>
  );
}
