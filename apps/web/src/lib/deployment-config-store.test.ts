import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const read = (relative: string) => readFileSync(new URL(relative, import.meta.url), "utf8");

describe("deployment config SSR plumbing", () => {
  it("stores the runtime MATTRAX_CLOUD binding on the request", () => {
    const middleware = read("../server/middleware.ts");

    expect(middleware).toContain(
      "setDeploymentConfig(event.request, { cloud: bindings.MATTRAX_CLOUD })",
    );
  });

  it("injects the cloud flag before hydration and reads it back on the client", () => {
    const document = read("../Document.tsx");

    expect(document).toContain("getDeploymentConfig(request)?.cloud");
    expect(document).toContain("window.__MATTRAX_CLOUD__");
    expect(document).toContain("window.__MATTRAX_CLOUD__=");
  });

  it("takes MATTRAX_CLOUD from the Worker binding and Node environment", () => {
    const bindings = read("../server/bindings.ts");

    expect(bindings).toContain("flag(env.MATTRAX_CLOUD)");
    expect(bindings).toContain("flag(process.env.MATTRAX_CLOUD)");
  });

  it("stamps the release version at build time", () => {
    const vite = read("../../vite.config.ts");

    expect(vite).toContain("__MATTRAX_VERSION__: JSON.stringify(serverVersion)");
    expect(vite).toContain("process.env.MATTRAX_VERSION");
  });
});
