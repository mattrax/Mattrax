import { defineConfig, devices } from "@playwright/test";

export default defineConfig({
  testMatch: "*.spec.ts",
  workers: 1,
  globalSetup: "./setup.ts",
  use: { baseURL: "http://localhost:9105", trace: "retain-on-failure" },
  projects: [{ name: "chromium", use: { ...devices["Desktop Chrome"] } }],
  reporter: [["list"], ["html", { open: "never" }]],
});