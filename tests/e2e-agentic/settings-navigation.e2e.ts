import { expect } from "e2e";
import { test } from "./fixtures.ts";

test.describe("settings redirects", () => {
  test("forwards the old Legal address to About before rendering", async ({
    app,
    browser,
    screen,
    tenant,
  }) => {
    await app.open(`/t/${tenant.slug}/settings/legal`);

    await expect(browser).toHaveURL(new RegExp(`/t/${tenant.slug}/settings/about$`));
    await expect(screen.getByRole("heading", "About", { exact: true })).toBeVisible();
  });
});
