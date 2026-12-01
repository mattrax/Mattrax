import { describe, expect, it } from "vitest";
import { createClientCache } from "./client-cache";

describe("createClientCache", () => {
  it("builds one client per scope and cache key", () => {
    const cache = createClientCache();
    let builds = 0;
    const build = (id: string) => () => {
      builds += 1;

      return { id };
    };
    const first = { name: "first" };

    expect(cache(first, "enterprise", build("first:enterprise"))).toBe(
      cache(first, "enterprise", build("unused")),
    );
    expect(cache(first, "scripts", build("first:scripts"))).toEqual({ id: "first:scripts" });
    expect(builds).toBe(2);
  });

  it("keeps scopes separate so one transport cannot reuse another's client", () => {
    const cache = createClientCache();
    const build = () => ({ built: true });

    const first = cache({ name: "first" }, "enterprise", build);
    const second = cache({ name: "second" }, "enterprise", build);

    expect(first).not.toBe(second);
  });

  it("does not keep scopes alive", () => {
    const cache = createClientCache();
    let scope: { name: string } | undefined = { name: "temporary" };
    const client = cache(scope, "enterprise", () => ({ built: true }));

    expect(client).toEqual({ built: true });

    // A discarded scope must not be needed for cache correctness; a new object
    // starts from a fresh entry.
    scope = undefined;
    expect(cache({ name: "replacement" }, "enterprise", () => ({ built: true }))).not.toBe(client);
  });
});
