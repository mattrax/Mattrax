import { mkdtemp } from "node:fs/promises";
import { spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import { MTTX, SERVER, announcedCode, createTenant, keycloakLogin, mttxEnv, startMttx } from "./setup";

async function login(tenant: string) {
  const home = await mkdtemp(join(tmpdir(), "journeys-mttx-"));
  const started = startMttx(["auth", "login", "--server", SERVER, "--tenant", tenant], mttxEnv(home));
  return { home, exit: started.exit, ...(await announcedCode(started.output)) };
}

test("approving the code on the web page signs the terminal in", async ({ page }) => {
  const tenant = await createTenant();
  const started = await login(tenant);
  await page.goto(started.url);
  await page.getByRole("button", { name: "Sign in with Keycloak OIDC" }).click();
  await keycloakLogin(page, "alice");
  await page.getByLabel("Code shown on the terminal or device").fill(started.code);
  await page.getByRole("button", { name: "Approve" }).click();
  await expect(page.getByText("Approved.")).toBeVisible();
  expect(await started.exit).toBe(0);
  const tenants = spawnSync(MTTX, ["tenants", "list", "--server", SERVER], {
    env: mttxEnv(started.home),
    encoding: "utf8",
  });
  expect(tenants.status).toBe(0);
  expect(tenants.stdout.toLowerCase()).toContain(tenant);
});

test("denying the code on the web page makes mttx fail", async ({ page }) => {
  const tenant = await createTenant();
  const started = await login(tenant);
  await page.goto(started.url);
  await page.getByRole("button", { name: "Sign in with Keycloak OIDC" }).click();
  await keycloakLogin(page, "alice");
  await page.getByLabel("Code shown on the terminal or device").fill(started.code);
  await page.getByRole("button", { name: "Deny" }).click();
  await expect(page.getByText("Denied.")).toBeVisible();
  expect(await started.exit).not.toBe(0);
});
