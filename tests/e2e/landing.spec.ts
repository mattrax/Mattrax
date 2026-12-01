import { randomUUID } from "node:crypto";
import { expect, test } from "@playwright/test";
import { gotoHydrated, register } from "./helpers";

/** The landing page is a cacheable shell; bust the local/edge cache per test. */
const landingUrl = () => `/?e2e=${randomUUID()}`;

/**
 * The marketing shell is the first page most people meet, and it is the only
 * place where the header is not inside the dashboard app shell. These checks
 * cover the chrome that keyboard and screen-reader users rely on.
 */
test.describe("landing without JavaScript", () => {
  test.use({ javaScriptEnabled: false });

  test("renders a real signed-out primary CTA in the server HTML", async ({ page }) => {
    await page.goto(landingUrl(), { waitUntil: "domcontentloaded" });

    const cta = page.getByRole("link", { name: "Start free", exact: true }).first();

    await expect(cta).toBeVisible();
    await expect(cta).toHaveAttribute("href", "/register");
  });
});

test.describe("landing auth state", () => {
  test.setTimeout(120_000);

  test("session-gated CTAs and signed-in/signed-out CTAs", async ({ page }) => {
    // An anonymous visitor has no session cookie, so the public-page fast path
    // settles signed out locally instead of paying a /getSession round trip
    // (#714). Registration is the only correct destination, immediately.
    let anonymousSessionRequests = 0;
    await page.route("**/api/v1/getSession", async (route) => {
      anonymousSessionRequests += 1;
      await route.continue();
    });

    try {
      await page.context().clearCookies();
      await page.setViewportSize({ width: 390, height: 844 });
      await gotoHydrated(page, landingUrl());

      await page.getByRole("button", { name: "Open navigation menu" }).click();
      const menu = page.locator("#landing-site-menu");
      await expect(menu).toBeVisible();

      await expect(menu.getByRole("link", { name: "Start free", exact: true })).toBeVisible();
      await expect(menu.getByRole("link", { name: "Open dashboard", exact: true })).toHaveCount(0);
      expect(anonymousSessionRequests).toBe(0);
    } finally {
      await page.unroute("**/api/v1/getSession");
    }

    // Original case: "shows the registration CTA to a signed-out visitor".
    await page.context().clearCookies();
    await gotoHydrated(page, landingUrl());

    await expect(page.getByRole("link", { name: "Start free", exact: true }).first()).toBeVisible();
    await expect(page.getByRole("link", { name: "Open dashboard", exact: true })).toHaveCount(0);
    await expect(page.getByRole("link", { name: "Sign up", exact: true })).toHaveCount(0);

    // A signed-in visitor still asks the API before offering either
    // destination: the presence shadow only exists to say a session is worth
    // resolving, and no wrong link may appear while that is in flight.
    await page.setViewportSize({ width: 1440, height: 900 });
    await register(page);

    let signedInRequests = 0;
    let signedInRelease!: () => void;
    const signedInGate = new Promise<void>((resolve) => {
      signedInRelease = resolve;
    });

    await page.route("**/api/v1/getSession", async (route) => {
      signedInRequests += 1;
      await signedInGate;
      await route.continue();
    });

    try {
      await page.goto(landingUrl(), { waitUntil: "domcontentloaded" });
      await page.waitForFunction(() => document.documentElement.dataset.hydrated === "true");

      // The hero, pricing and closing sections all wait for the session.
      await expect(page.getByRole("link", { name: "Start free", exact: true })).toHaveCount(0);
      await expect(page.getByRole("link", { name: "Open dashboard", exact: true })).toHaveCount(0);

      signedInRelease();
      await expect(
        page.getByRole("link", { name: "Open dashboard", exact: true }).first(),
      ).toBeVisible();
      expect(signedInRequests).toBeGreaterThan(0);
    } finally {
      signedInRelease();
      await page.unroute("**/api/v1/getSession");
    }

    // Original case: "swaps marketing and auth CTAs for a signed-in visitor".
    await gotoHydrated(page, landingUrl());

    await expect(
      page.getByRole("link", { name: "Open dashboard", exact: true }).first(),
    ).toBeVisible();
    await expect(page.getByRole("link", { name: "Start free", exact: true })).toHaveCount(0);

    await gotoHydrated(page, "/login");
    await expect(page.getByText("Already signed in.", { exact: false })).toBeVisible();
    await expect(page.getByRole("link", { name: "Sign up", exact: true })).toHaveCount(0);
    await expect(
      page.getByRole("link", { name: "Open dashboard", exact: true }).first(),
    ).toBeVisible();

    await gotoHydrated(page, "/register");
    await expect(page.getByText(/You're already signed in as/, { exact: false })).toBeVisible();
    await expect(page.getByRole("link", { name: "Sign in", exact: true })).toHaveCount(0);
    await expect(
      page.getByRole("link", { name: "Open dashboard", exact: true }).first(),
    ).toBeVisible();
  });

  test("a session without the presence shadow still resolves signed in", async ({ page }) => {
    await register(page);

    // Drop only the JS-readable shadow, as a browser that signed in before the
    // shadow existed would. The HttpOnly session cookie is untouched.
    const cookies = await page.context().cookies();
    await page.context().clearCookies();
    await page
      .context()
      .addCookies(cookies.filter((cookie) => cookie.name !== "mattrax_session_presence"));

    await gotoHydrated(page, landingUrl());

    await expect(
      page.getByRole("link", { name: "Open dashboard", exact: true }).first(),
    ).toBeVisible();
    await expect(page.getByRole("link", { name: "Start free", exact: true })).toHaveCount(0);

    // The server reseeded the shadow from the session cookie, so the next
    // document load can take the cheap path without risking a false sign-out.
    await expect
      .poll(
        async () =>
          (await page.context().cookies()).find(
            (cookie) => cookie.name === "mattrax_session_presence",
          )?.value,
      )
      .toMatch(/^v1\./);
  });
});

test.describe("landing chrome", () => {
  test.setTimeout(120_000);

  test("skip link, labelled navigation and mobile menu", async ({ page }) => {
    await gotoHydrated(page, "/");

    // Original case: "offers a skip link that moves focus past the header".
    const skip = page.getByRole("link", { name: "Skip to content" });

    // Visually hidden until focused.
    await skip.focus();
    await expect(skip).toBeVisible();
    await expect(skip).toBeFocused();

    await skip.click();
    await expect(page).toHaveURL(/#main-content$/);
    await expect(page.locator("#main-content")).toBeFocused();

    // Original case: "labels the primary navigation".
    const primary = page.getByRole("navigation", { name: "Primary" });

    await expect(primary).toBeVisible();
    await expect(primary.getByRole("link", { name: "Pricing", exact: true })).toBeVisible();

    // Original case: "opens the mobile menu and closes it with Escape".
    await page.setViewportSize({ width: 390, height: 844 });
    await gotoHydrated(page, "/");

    const trigger = page.getByRole("button", { name: "Open navigation menu" });
    const menu = page.getByRole("navigation", { name: "Site" });

    await expect(trigger).toBeVisible();
    await expect(menu).toBeHidden();

    await trigger.click();
    await expect(menu).toBeVisible();
    await expect(menu.getByRole("link", { name: "Pricing", exact: true })).toBeVisible();

    // Native popover light dismiss: Escape closes without a JS listener.
    await page.keyboard.press("Escape");
    await expect(menu).toBeHidden();
  });
});
