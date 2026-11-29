import { Effect, Layer, Option } from "effect";
import { FetchHttpClient } from "effect/http";
import { NodeServices } from "@effect/platform-node";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { CliRuntime, processRuntimeLayer } from "./runtime.ts";
import type { ResolvedSettings, SettingsFlags } from "./settings.ts";

const flags = (): SettingsFlags => ({
  url: Option.some("https://mattrax.test"),
  token: Option.some("mtx_runtime_test_token_123456"),
  tenant: Option.none(),
  json: false,
  yes: false,
});

const settings: ResolvedSettings = {
  url: "https://mattrax.test",
  token: "mtx_runtime_test_token_123456",
  tenant: undefined,
  configPath: "/nonexistent/mattrax-cli-runtime-test/config.json",
  sources: { url: "flag", token: "flag", tenant: undefined },
};

const runtimeLayer = processRuntimeLayer.pipe(
  Layer.provide(Layer.mergeAll(NodeServices.layer, FetchHttpClient.layer)),
);

describe("CLI runtime boundary", () => {
  const previousConfig = process.env.MATTRAX_CONFIG;

  beforeAll(() => {
    // Avoid reading the developer's real configuration file.
    process.env.MATTRAX_CONFIG = settings.configPath;
  });

  afterAll(() => {
    if (previousConfig === undefined) delete process.env.MATTRAX_CONFIG;
    else process.env.MATTRAX_CONFIG = previousConfig;
  });

  it("resolves settings without exposing FileSystem or Path to callers", async () => {
    const resolved = await Effect.runPromise(
      Effect.gen(function* () {
        const runtime = yield* CliRuntime;

        return yield* runtime.resolveSettings(flags());
      }).pipe(Effect.provide(runtimeLayer)),
    );

    expect(resolved.url).toBe("https://mattrax.test");
    expect(resolved.token).toBe("mtx_runtime_test_token_123456");
  });

  it("reuses one API client for repeated calls with the same origin and token", async () => {
    const [first, second, otherToken, otherOrigin] = await Effect.runPromise(
      Effect.gen(function* () {
        const runtime = yield* CliRuntime;
        const first = yield* runtime.api(settings);
        const second = yield* runtime.api(settings);
        const otherToken = yield* runtime.api({ ...settings, token: "mtx_other_token_123456" });
        const otherOrigin = yield* runtime.api({ ...settings, url: "https://other.test" });

        return [first, second, otherToken, otherOrigin];
      }).pipe(Effect.provide(runtimeLayer)),
    );

    expect(first).toBe(second);
    expect(otherToken).not.toBe(first);
    expect(otherOrigin).not.toBe(first);
  });
});
