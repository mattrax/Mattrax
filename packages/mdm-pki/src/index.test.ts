import { describe, expect, it } from "vitest";
import { makePkijsLoader } from "./index.js";

describe("lazy pkijs loading", () => {
  it("shares one in-flight import across concurrent callers", async () => {
    let calls = 0;
    let start!: () => void;
    const started = new Promise<void>((resolve) => {
      start = resolve;
    });
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });

    const load = makePkijsLoader(async () => {
      calls++;
      start();
      await gate;

      return import("pkijs");
    });

    const first = load();
    const second = load();
    await started;
    release();

    const [a, b] = await Promise.all([first, second]);

    expect(calls).toBe(1);
    expect(a).toBe(b);
  });

  it("retries after a rejected import instead of caching the failure", async () => {
    let calls = 0;

    const load = makePkijsLoader(async () => {
      calls++;

      if (calls === 1) throw new Error("transient chunk failure");

      return import("pkijs");
    });

    await expect(load()).rejects.toThrow("transient chunk failure");
    await expect(load()).resolves.toBe(await import("pkijs"));

    expect(calls).toBe(2);
  });
});
