import type { E2EConfig } from "e2e";
import { web } from "@e2e-dev/web";

/**
 * An e2e (agentic) suite beside the Playwright suite. Test files use the
 * `.e2e.ts` suffix so `playwright test` never collects them.
 *
 * `E2E_BASE_URL` targets an already-running server (CI, staging). Without it
 * the runner boots the same script Playwright's `webServer` uses.
 */
const baseURL = process.env.E2E_BASE_URL ?? "http://localhost:9050";
const externalServer = Boolean(process.env.E2E_BASE_URL);

export default {
  // Reuse the workspace project id so cache entries stay stable across checkouts.
  projectId: "@mattrax/workspace",
  tests: ["tests/e2e-agentic/**/*.e2e.ts"],
  // Match packages/config/playwright.config.ts.
  timeout: 60_000,
  assertionTimeout: 15_000,
  fullyParallel: true,
  workers: Number(process.env.E2E_WORKERS ?? 4),
  output: ".e2e",
  targets: [
    {
      name: "web",
      engine: web({
        browser: "chromium",
        viewport: { width: 1440, height: 900 },
      }),
      app: {
        url: baseURL,
        ...(externalServer
          ? {}
          : {
              command: {
                executable: "pnpm",
                args: ["exec", "tsx", "apps/web/scripts/e2e-server.ts"],
                reuseExisting: true,
                log: ".e2e/logs/app.log",
                startupTimeout: 180_000,
              },
            }),
      },
    },
  ],
} satisfies E2EConfig;
