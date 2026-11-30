import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  UPDATE_CHECK_LIMIT,
  UPDATE_CHECK_WINDOW_MS,
  UPDATE_LIMIT_STORE_SWEEP_THRESHOLD,
  consumeUpdateCheckLimit,
} from "./deploymentRoutes.js";

const read = (name: string) => readFileSync(join(import.meta.dirname, name), "utf8");

describe("manual update-check limit", () => {
  it("allows the configured number of checks and then denies with a retry hint", () => {
    const store = new Map<string, { count: number; resetAt: number }>();
    const now = 1_000;

    for (let index = 0; index < UPDATE_CHECK_LIMIT; index += 1)
      expect(consumeUpdateCheckLimit(store, "client", now).allowed).toBe(true);

    const denied = consumeUpdateCheckLimit(store, "client", now);

    expect(denied.allowed).toBe(false);
    expect(denied.retryAfterSeconds).toBeGreaterThan(0);
  });

  it("mounts both endpoints and disables them on the hosted product", () => {
    const app = read("app.ts");
    const routes = read("deploymentRoutes.ts");

    expect(routes).toContain('"/api/deployment/update"');
    expect(routes).toContain('"/api/deployment/update/check"');
    expect(app).toContain("deploymentUpdateRoutes({");
    expect(app).toContain("disabled: hostedDeployment");
    expect(app).toContain("MATTRAX_CLOUD");
  });

  it("reports the stamped release version from /api/version", () => {
    const app = read("app.ts");

    expect(app).toContain("serverVersion(apiEnv.MATTRAX_VERSION)");
    expect(app).toContain('"GET",\n    "/api/version"');
  });

  it("sweeps expired keys before the map grows without bound", () => {
    const store = new Map<string, { count: number; resetAt: number }>();
    const now = 1_000;

    for (let index = 0; index <= UPDATE_LIMIT_STORE_SWEEP_THRESHOLD; index += 1)
      store.set(`expired-${index}`, { count: 1, resetAt: now - 1 });

    consumeUpdateCheckLimit(store, "live", now);

    expect(store.has("expired-0")).toBe(false);
    expect(store.has("live")).toBe(true);
  });

  it("scopes counters per client and resets after the window", () => {
    const store = new Map<string, { count: number; resetAt: number }>();
    const now = 1_000;

    for (let index = 0; index < UPDATE_CHECK_LIMIT; index += 1)
      consumeUpdateCheckLimit(store, "first", now);

    expect(consumeUpdateCheckLimit(store, "first", now).allowed).toBe(false);
    expect(consumeUpdateCheckLimit(store, "second", now).allowed).toBe(true);
    expect(consumeUpdateCheckLimit(store, "first", now + UPDATE_CHECK_WINDOW_MS).allowed).toBe(
      true,
    );
  });
});
