import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import { createTenant, keycloakLogin } from "./setup";

async function signIn(page: Page, tenant: string, provider: string, user: string) {
  await page.goto(`/login/${tenant}`);
  await page.getByRole("button", { name: `Sign in with ${provider}` }).click();
  await keycloakLogin(page, user);
}

test("OIDC sign-in as an administrator lands on the tenant with a session", async ({ page }) => {
  const tenant = await createTenant();
  await signIn(page, tenant, "Keycloak OIDC", "alice");
  await page.waitForURL(`**/t/${tenant}`);
  const session = await page.request.get("/api/v1/auth/session");
  expect(session.status()).toBe(200);
  expect(await session.json()).toMatchObject({ actor: { email: "alice@example.test" } });
});

test("OIDC sign-in by someone not granted access is refused", async ({ page }) => {
  const tenant = await createTenant();
  await signIn(page, tenant, "Keycloak OIDC", "bob");
  await page.waitForURL(/\/auth\/sso\/callback/);
  await expect(page.locator("body")).toContainText("not-granted");
  expect((await page.request.get("/api/v1/auth/session")).status()).toBe(401);
});

test("SAML sign-in as an administrator lands on the tenant with a session", async ({ page }) => {
  const tenant = await createTenant();
  await signIn(page, tenant, "Keycloak SAML", "alice");
  await page.waitForURL(`**/t/${tenant}`);
  const session = await page.request.get("/api/v1/auth/session");
  expect(session.status()).toBe(200);
  expect(await session.json()).toMatchObject({ actor: { email: "alice@example.test" } });
});

test("SAML sign-in by someone not granted access is refused", async ({ page }) => {
  const tenant = await createTenant();
  await signIn(page, tenant, "Keycloak SAML", "bob");
  await page.waitForURL(/\/auth\/sso\/acs/);
  await expect(page.locator("body")).toContainText("not-granted");
  expect((await page.request.get("/api/v1/auth/session")).status()).toBe(401);
});

test("a sign-in whose browser lost its binding cookie is refused", async ({ page, context }) => {
  const tenant = await createTenant();
  await page.goto(`/login/${tenant}`);
  await page.getByRole("button", { name: "Sign in with Keycloak OIDC" }).click();
  await page.waitForURL(/localhost:8180\//);
  await context.clearCookies({ name: "__Host-mattrax_signin" });
  await keycloakLogin(page, "alice");
  await page.waitForURL(/\/auth\/sso\/callback/);
  await expect(page.locator("body")).toContainText("sign-in-binding");
  expect((await page.request.get("/api/v1/auth/session")).status()).toBe(401);
});

test("signing out ends the session", async ({ page }) => {
  const tenant = await createTenant();
  await signIn(page, tenant, "Keycloak OIDC", "alice");
  await page.waitForURL(`**/t/${tenant}`);
  expect(await page.evaluate(async () => (await fetch("/api/v1/auth/session", { method: "DELETE" })).status)).toBe(204);
  expect((await page.request.get("/api/v1/auth/session")).status()).toBe(401);
});