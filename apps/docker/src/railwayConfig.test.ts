import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const root = join(import.meta.dirname, "..");
type RailwayConfig = {
  readonly build?: { readonly builder?: string; readonly dockerfilePath?: string };
  readonly deploy?: {
    readonly healthcheckPath?: string;
    readonly healthcheckTimeout?: number;
    readonly restartPolicyType?: string;
    readonly restartPolicyMaxRetries?: number;
    readonly numReplicas?: number;
    readonly requiredMountPath?: string;
    readonly drainingSeconds?: number;
  };
};

const railway = JSON.parse(readFileSync(join(root, "railway.json"), "utf8")) as RailwayConfig;
const docs = readFileSync(
  join(import.meta.dirname, "..", "..", "..", "docs", "operations", "railway.md"),
  "utf8",
);

describe("Railway deployment config", () => {
  it("builds the public image from the repository Dockerfile", () => {
    expect(railway.build).toEqual({
      builder: "DOCKERFILE",
      dockerfilePath: "apps/docker/Dockerfile",
    });
  });

  it("uses the liveness endpoint and keeps one replica with a durable mount", () => {
    expect(railway.deploy).toMatchObject({
      healthcheckPath: "/api/health",
      healthcheckTimeout: 300,
      restartPolicyType: "ON_FAILURE",
      restartPolicyMaxRetries: 10,
      numReplicas: 1,
      requiredMountPath: "/data",
      drainingSeconds: 20,
    });
  });

  it("documents the public GHCR package and the required edge settings", () => {
    expect(docs).toContain("ghcr.io/mattrax/mattrax");
    expect(docs).toContain("visibility to **Public**");
    expect(docs).toContain("MATTRAX_EDGE=cloudfront");
    expect(docs).toContain("MATTRAX_EDGE_ORIGIN_SECRET");
    expect(docs).toContain("/api/health");
    expect(docs).toContain("/data");
    expect(docs).toContain("one replica");
    expect(docs).not.toMatch(/AUTH_SECRET\s*=\s*[A-Za-z0-9+/]{20,}/);
  });
});
