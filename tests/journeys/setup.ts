import { spawn, execFileSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, openSync, readFileSync, writeFileSync } from "node:fs";
import { mkdtemp, readFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { expect } from "@playwright/test";
import type { Page } from "@playwright/test";

export const SERVER = "http://localhost:9105";
export const KEYCLOAK = "http://localhost:8180/realms/mattrax";
export const LANDING = "http://localhost:9060";
export const MTTX = fileURLToPath(new URL("../../target/debug/mttx", import.meta.url));
const MATTRAX = fileURLToPath(new URL("../../target/debug/mattrax", import.meta.url));
const ROOT = fileURLToPath(new URL("../../", import.meta.url));
const LANDING_DIR = join(ROOT, "apps/landing");
const LANDING_LOG = join(tmpdir(), "mattrax-journeys-landing.log");
const LANDING_DATABASE = "989221c1-bf46-47f0-bf72-d05646773465";
const SETUP_SECRET = "journeys-setup-secret";
const PASSWORD = "password";

export default async function globalSetup() {
  ensureDevVars();
  execFileSync("pnpm", ["--filter", "@mattrax/landing", "exec", "cf", "d1", "migrations", "apply", LANDING_DATABASE, "--local"], { stdio: "pipe" });
  const landing = spawn("pnpm", ["--filter", "@mattrax/landing", "dev"], {
    cwd: ROOT,
    detached: true,
    stdio: ["ignore", openSync(LANDING_LOG, "w"), "inherit"],
  });
  const stopLanding = () => {
    if (landing.pid !== undefined) process.kill(-landing.pid);
  };
  const data = await mkdtemp(join(tmpdir(), "mattrax-journeys-"));
  const server = spawn(MATTRAX, ["serve"], {
    cwd: data,
    env: {
      ...process.env,
      MATTRAX_PUBLIC_URL: SERVER,
      MATTRAX_LISTEN_ADDR: "127.0.0.1:9105",
      MATTRAX_DATA_DIR: data,
      MATTRAX_SERVICES: "on",
      MATTRAX_SERVICES_URL: LANDING,
      MATTRAX_UNSAFE_EGRESS: "on",
      MATTRAX_TENANT_CREATORS: `secret:${createHash("sha256").update(SETUP_SECRET).digest("hex")},services`,
    },
    stdio: ["ignore", openSync(join(data, "server.log"), "w"), "inherit"],
  });
  try {
    await waitFor(`${LANDING}/services/login`, () => true, 180_000);
    await waitFor(`${SERVER}/api/v1/health`, (body) => body.includes('"state":"connected"'), 120_000);
  } catch (error) {
    server.kill();
    stopLanding();
    throw error;
  }
  return async () => {
    server.kill();
    stopLanding();
  };
}

function ensureDevVars() {
  const file = join(LANDING_DIR, ".dev.vars");
  const text = existsSync(file) ? readFileSync(file, "utf8") : "";
  const names = new Set(text.split("\n").map((line) => line.split("=")[0]));
  const missing = [
    ["BETTER_AUTH_SECRET", randomBytes(32).toString("base64")],
    ["STRIPE_API_KEY", "sk_test_journeys"],
  ].filter(([name]) => !names.has(name));
  if (missing.length === 0) return;
  const separator = text === "" || text.endsWith("\n") ? "" : "\n";
  writeFileSync(file, text + separator + missing.map(([name, value]) => `${name}=${value}\n`).join(""));
}

async function waitFor(url: string, ready: (text: string) => boolean, timeout: number) {
  const deadline = Date.now() + timeout;
  for (;;) {
    const text = await fetch(url).then(
      (response) => (response.ok ? response.text() : undefined),
      () => undefined,
    );
    if (text !== undefined && ready(text)) return;
    if (Date.now() > deadline) throw new Error(`${url} did not become ready`);
    await new Promise((resolve) => {
      setTimeout(resolve, 500);
    });
  }
}

export async function emailedCode(email: string): Promise<string> {
  let code = "";
  await expect
    .poll(
      async () => {
        const log = await readFile(LANDING_LOG, "utf8");
        const message = log.slice(log.lastIndexOf(`[mail] to=${email} `));
        code = message.match(/\b(\d{8})\b/)?.[1] ?? "";
        return code;
      },
      { timeout: 30_000 },
    )
    .not.toBe("");
  return code;
}

export function journeyEmail(): string {
  return `journeys-${randomBytes(4).toString("hex")}@example.test`;
}

export async function createTenant(): Promise<string> {
  const tenant = `tnt_0${randomBytes(13).toString("hex").slice(0, 25)}`;
  const response = await fetch(`${SERVER}/api/v1/tenants`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      tenant_id: tenant,
      name: "Journeys",
      setup_secret: SETUP_SECRET,
      config: {
        tenant: {
          id: tenant,
          name: "Journeys",
          providers: [
            { id: "kc-oidc", name: "Keycloak OIDC", oidc: { issuer: KEYCLOAK, client_id: "mattrax" } },
            { id: "kc-saml", name: "Keycloak SAML", saml: { metadata_url: `${KEYCLOAK}/protocol/saml/descriptor` } },
          ],
          access: [
            { provider: "kc-oidc", email: "alice@example.test", role: "administrator" },
            { provider: "kc-saml", email: "alice@example.test", role: "administrator" },
          ],
        },
      },
    }),
  });
  if (!response.ok) throw new Error(`creating the tenant failed: ${response.status} ${await response.text()}`);
  return tenant;
}

export async function keycloakLogin(page: Page, username: string) {
  await page.waitForURL(/localhost:8180\//);
  await page.locator("#username").fill(username);
  await page.locator("#password").fill(PASSWORD);
  await page.locator("#kc-login").click();
}

export function startMttx(args: string[], env: NodeJS.ProcessEnv) {
  const child = spawn(MTTX, args, { env });
  let output = "";
  child.stdout.on("data", (chunk) => (output += chunk));
  child.stderr.on("data", (chunk) => (output += chunk));
  const exit = new Promise<number>((resolve) => {
    child.on("exit", (code) => resolve(code ?? 1));
  });
  return { exit, output: () => output };
}

export function capture(text: string, pattern: RegExp): string {
  const match = text.match(pattern);
  if (!match) throw new Error(`${pattern} did not match the output`);
  return match[1];
}

export async function announcedCode(output: () => string) {
  await expect.poll(output, { timeout: 30_000 }).toMatch(/Enter this code on that page: \S+/);
  return {
    url: capture(output(), /^ {2}(\S+)$/m),
    code: capture(output(), /Enter this code on that page: (\S+)/),
  };
}

export function mttxEnv(home: string): NodeJS.ProcessEnv {
  const bin = join(home, "bin");
  mkdirSync(bin, { recursive: true });
  for (const name of ["open", "xdg-open"]) {
    writeFileSync(join(bin, name), "#!/bin/sh\nexit 0\n");
    chmodSync(join(bin, name), 0o755);
  }
  return {
    ...process.env,
    XDG_CONFIG_HOME: home,
    MATTRAX_SERVICES: "off",
    PATH: `${bin}:${process.env.PATH}`,
  };
}