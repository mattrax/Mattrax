import { test as base } from "@e2e-dev/web";
import { randomUUID } from "node:crypto";
import { e2eBaseURL, readSharedSession } from "../../packages/config/e2e-shared-session.ts";

export type Tenant = { readonly id: string; readonly slug: string };

/**
 * Reuse the Playwright global-setup session while both suites coexist.
 *
 * The e2e runner has its own session store (`test.setup` + `{ session }`),
 * which is encrypted and deleted after the run. The Playwright suite already
 * writes a cookie snapshot to the temp directory, so this fixture reads that
 * file instead of registering a second account per run.
 */
export const test = base.extend<{ tenant: Tenant }>({
  tenant: async ({ browser, request }, use) => {
    const session = readSharedSession();

    if (!session) {
      throw new Error(
        "No shared e2e session. Run the Playwright global setup (pnpm test:e2e) once, or convert the registration helper.",
      );
    }

    await browser.setCookies(
      session.state.cookies.map((cookie) => ({
        name: cookie.name,
        value: cookie.value,
        domain: cookie.domain,
        path: cookie.path,
        expires: cookie.expires,
        httpOnly: cookie.httpOnly,
        secure: cookie.secure,
        sameSite: cookie.sameSite,
      })),
    );

    const cookieHeader = (await browser.cookies())
      .map((cookie) => `${cookie.name}=${cookie.value}`)
      .join("; ");
    const name = `E2E Tenant ${randomUUID().slice(0, 4)}`;
    const slug = `${name.toLowerCase().replaceAll(/[^a-z0-9]+/g, "-")}-${randomUUID().slice(0, 8)}`;
    const response = await request.post("/api/v1/tenants", {
      headers: {
        "content-type": "application/json",
        cookie: cookieHeader,
        origin: e2eBaseURL(),
        "x-effect-auth-csrf": "1",
      },
      json: { name, slug },
    });

    if (response.status >= 300) {
      throw new Error(`Tenant creation failed (${response.status}): ${await response.text()}`);
    }

    const created = await response.json<{ id: string }>();

    await use({ id: created.id, slug });
  },
});
