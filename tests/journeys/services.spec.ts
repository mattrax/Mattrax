import { spawnSync } from "node:child_process";
import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import { LANDING, MTTX, SERVER, announcedCode, capture, emailedCode, journeyEmail, mttxEnv, startMttx } from "./setup";

async function signInToCloud(page: Page, email: string) {
  await page.waitForLoadState("networkidle");
  await page.getByPlaceholder("you@company.com").fill(email);
  await page.getByRole("button", { name: "Continue with email" }).click();
  await page.getByLabel("Sign-in code").fill(await emailedCode(email));
}

test("web: sign in with Mattrax, create a tenant and see it on the Services dashboard", async ({ page }) => {
  const email = journeyEmail();
  await page.goto("/login");
  await page.getByRole("button", { name: "Sign in with Mattrax" }).click();
  await signInToCloud(page, email);
  await page.waitForURL(/\/services\/consent/);
  await page.getByRole("button", { name: "Allow" }).click();
  await page.waitForURL(`${SERVER}/**`);
  expect((await page.request.get("/api/v1/auth/session")).status()).toBe(200);

  await page.goto("/new");
  const form = page.locator("form", { hasText: "Continue with Mattrax" });
  await form.getByLabel("Tenant name").fill("Journeys Cloud");
  await form.getByRole("button", { name: "Continue with Mattrax" }).click();
  await page.waitForURL(/\/services\/tenant-grant/);
  await page.getByRole("button", { name: "Create tenant" }).click();
  const link = page.locator('a[href^="/t/"]');
  await expect(link).toBeVisible({ timeout: 30_000 });
  const tenant = (await link.getAttribute("href"))?.slice("/t/".length) ?? "";
  await link.click();
  await expect(page).toHaveURL(`${SERVER}/t/${tenant}`);

  await page.goto(`${LANDING}/services`);
  await expect(page.getByText("localhost:9105")).toBeVisible();
  await expect(page.getByText("Journeys Cloud")).toBeVisible();
});

test("cli: mttx signs in to the account and creates a tenant", async ({ page }) => {
  const email = journeyEmail();
  const home = await mkdtemp(join(tmpdir(), "journeys-account-"));
  const env = { ...mttxEnv(home), MATTRAX_SERVICES: "on", MATTRAX_SERVICES_URL: LANDING };
  const started = startMttx(["auth", "login"], env);
  const approval = await announcedCode(started.output);
  await page.goto(approval.url);
  await signInToCloud(page, email);
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("button", { name: "Allow" }).click();
  await expect(page.getByText("The CLI is signed in")).toBeVisible();
  expect(await started.exit).toBe(0);

  const init = spawnSync(MTTX, ["init", "--server", SERVER, "--name", "Journeys CLI", "--config", join(home, "mattrax.yaml")], { env, encoding: "utf8" });
  expect(init.stdout + init.stderr).toContain("Created tenant");
  expect(init.status).toBe(0);
  const id = capture(init.stdout, /Created tenant (tnt_\S+)/);

  const tenants = spawnSync(MTTX, ["tenants", "list", "--server", SERVER], { env, encoding: "utf8" });
  expect(tenants.status).toBe(0);
  expect(tenants.stdout.toLowerCase()).toContain(id.toLowerCase());
});
