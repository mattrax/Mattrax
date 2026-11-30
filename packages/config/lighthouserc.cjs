/**
 * Lighthouse budgets for the public pages.
 *
 * `pnpm lighthouse` builds the self-host dashboard and serves the built SSR
 * bundle on a production-shaped Node server (see `packages/config/scripts/lighthouse-server.mjs`).
 * Authenticated dashboard routes are intentionally out of scope; the app/auth
 * pages are measured for rendering, accessibility and agentic readiness but not
 * SEO, because robots.txt intentionally excludes them from indexing.
 *
 * Run with one sample per page locally and three in CI.
 */
const budgets = {
  "categories:performance": ["error", { minScore: 0.85 }],
  "categories:accessibility": ["error", { minScore: 1 }],
  "categories:best-practices": ["error", { minScore: 1 }],
  "categories:seo": ["error", { minScore: 1 }],
  "categories:agentic-browsing": ["error", { minScore: 1 }],
  // Core Web Vitals budgets measured on Lighthouse's mobile throttle. Local
  // runs measure ~160 ms TBT on the landing page; shared CI runners have
  // produced 639-1803 ms on the same build, so the ceiling absorbs runner
  // contention while still catching a real multi-hundred-ms regression.
  "largest-contentful-paint": ["error", { maxNumericValue: 2500 }],
  "cumulative-layout-shift": ["error", { maxNumericValue: 0.1 }],
  "total-blocking-time": ["error", { maxNumericValue: 900 }],
  "first-contentful-paint": ["error", { maxNumericValue: 2500 }],
  "errors-in-console": ["error", { maxLength: 0 }],
};

module.exports = {
  ci: {
    collect: {
      // PRs run one URL per matrix job (`LHCI_URL`); `main` runs all four in
      // one job. Both keep three samples per URL, so the median and the
      // statistical confidence are unchanged.
      url: process.env.LHCI_URL
        ? [process.env.LHCI_URL]
        : [
            "http://localhost:9050/",
            "http://localhost:9050/login",
            "http://localhost:9050/register",
            "http://localhost:9050/designer",
          ],
      startServerCommand: "node packages/config/scripts/lighthouse-server.mjs",
      startServerReadyPattern: "Lighthouse server ready",
      startServerReadyTimeout: 120000,
      // A single sample keeps the local loop fast. CI medians three runs to
      // damp runner noise. Sampling once per URL on pull requests was measured
      // on #893: it cut the job from 191s to 82s, but a single sample on
      // unchanged code failed the homepage performance budget (0.70 against
      // 0.85, 1837ms TBT against 500ms) and the designer budget (0.76 against
      // 0.8). A noisy sample is not a regression, so PRs keep three samples
      // until the budgets (or the runner) can absorb single-run variance.
      numberOfRuns: process.env.CI ? 3 : 1,
      settings: {
        // Lighthouse 13 adds the agentic-browsing category; request it
        // explicitly so the budget below is always collected.
        onlyCategories: [
          "performance",
          "accessibility",
          "best-practices",
          "seo",
          "agentic-browsing",
        ],
        chromeFlags: "--headless=new --no-sandbox --disable-dev-shm-usage",
      },
    },
    assert: {
      assertMatrix: [
        {
          // Public pages, excluding the app/auth routes below.
          matchingUrlPattern: "^(?!.*/(login|register|designer)$).*",
          assertions: budgets,
        },
        {
          // The app and auth pages deliberately carry `noindex`; SEO does not
          // apply to them. Accessibility and agentic readiness still do.
          matchingUrlPattern: ".*/(login|register)$",
          assertions: {
            ...budgets,
            "categories:seo": "off",
            "is-crawlable": "off",
          },
        },
        {
          // The designer is a client-rendered canvas editor: it mounts the
          // editing surface before the first paint. Locally it measures ~161 ms
          // TBT and 0.97 performance, but the shared CI runner has produced
          // 922-998 ms across three samples on the same bundle. It therefore
          // gets its own ceiling - still tight enough to catch a real
          // multi-hundred-ms regression - while first paint, layout shift and
          // accessibility stay at the shared budget.
          matchingUrlPattern: ".*/designer$",
          assertions: {
            ...budgets,
            "categories:seo": "off",
            "is-crawlable": "off",
            "categories:performance": ["error", { minScore: 0.75 }],
            "total-blocking-time": ["error", { maxNumericValue: 1200 }],
          },
        },
      ],
    },
    upload: {
      target: "filesystem",
      outputDir: ".lighthouseci",
    },
  },
};
