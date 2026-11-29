import { describe, expect, it } from "vitest";
import { servicesPortFromEnv } from "./config.ts";

describe("hosted services port", () => {
  it("defaults when PORT is absent or blank", () => {
    expect(servicesPortFromEnv({})).toBe(8788);
    expect(servicesPortFromEnv({ PORT: "  " })).toBe(8788);
  });

  it("decodes an explicit port", () => {
    expect(servicesPortFromEnv({ PORT: " 9797 " })).toBe(9797);
  });

  it.each(["0", "65536", "1.5", "nope", "-1"])("rejects invalid PORT %j", (PORT) => {
    expect(() => servicesPortFromEnv({ PORT })).toThrow(/PORT must be an integer/);
  });
});
