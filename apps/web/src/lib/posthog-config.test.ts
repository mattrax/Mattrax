import { Option } from "effect";
import { describe, expect, it } from "vitest";
import { decodePostHogBrowserConfig } from "./posthog-config";

describe("PostHog SSR config", () => {
  it("decodes the document's public config", () => {
    const decoded = decodePostHogBrowserConfig({
      key: "phc_public",
      host: "https://us.i.posthog.com",
      environment: "production",
      release: "abc123",
      deploymentId: "abc123",
    });

    expect(Option.isSome(decoded)).toBe(true);
    expect(Option.getOrUndefined(decoded)).toMatchObject({
      key: "phc_public",
      environment: "production",
    });
  });

  it("treats a missing or malformed injection as analytics disabled", () => {
    expect(Option.isNone(decodePostHogBrowserConfig(undefined))).toBe(true);
    expect(Option.isNone(decodePostHogBrowserConfig({ key: "phc_public" }))).toBe(true);
    expect(
      Option.isNone(decodePostHogBrowserConfig({ key: 1, host: "https://us.i.posthog.com" })),
    ).toBe(true);
  });
});
